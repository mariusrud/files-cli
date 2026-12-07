//! Rename, new folder and file, Trash and edit, and the dialogs they and a paste's name clash open:
//! a name prompt, the Trash confirm (Cancel is the default) and the conflict dialog. Renaming and
//! making an item are single metadata calls through `Fs`; the Trash runs as a job (`jobs.rs`).
//!
//! A paste's name clash arrives from the job's own thread (`jobs::Ask`, built in `App::new`) as a
//! `Question` with a reply channel; the job waits for the answer. Questions queue, and the dialog
//! shows the next one whenever no other overlay is open (`App::ask_next`).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::actions::{self, Action};
use crate::app::{App, Overlay};
use crate::jobs::{Answer, Job, Resolution};

/// A name clash a job is waiting on.
pub struct Question {
    pub item: PathBuf,
    pub taken: PathBuf,
    pub reply: Sender<Answer>,
}

/// The conflict dialog: the question, the highlighted choice and "apply to all".
pub struct ConflictView {
    pub q: Question,
    pub sel: usize,
    pub to_all: bool,
}

/// The dialog's choices, in order; the first is the default.
pub const CHOICES: &[(Resolution, &str)] =
    &[(Resolution::KeepBoth, "Keep both"), (Resolution::Replace, "Replace"), (Resolution::Skip, "Skip")];

/// `D`'s confirm: what goes, and whether the highlighted button is "Move to Trash" (not Cancel).
pub struct ConfirmView {
    pub items: Vec<PathBuf>,
    pub trash: bool,
}

/// Naming an item: rename, or a new folder or file just made under a placeholder name.
pub struct PromptView {
    pub path: PathBuf,
    pub title: String,
    pub text: String,
}

impl ConfirmView {
    pub fn question(&self) -> String {
        match self.items.as_slice() {
            [one] => format!("Move {} to the Trash?", name(one)),
            v => format!("Move {} items to the Trash?", v.len()),
        }
    }
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// Left and right (and `h`/`l`, Tab) between a dialog's buttons: -1, +1 or none.
fn step(k: KeyEvent) -> Option<isize> {
    match k.code {
        KeyCode::Left | KeyCode::Up | KeyCode::BackTab | KeyCode::Char('h' | 'k') => Some(-1),
        KeyCode::Right | KeyCode::Down | KeyCode::Tab | KeyCode::Char('l' | 'j') => Some(1),
        _ => None,
    }
}

fn quits(k: KeyEvent) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && actions::lookup(k) == Some(Action::Quit)
}

impl App {
    /// Shows the next waiting name clash, unless another overlay is open.
    pub(crate) fn ask_next(&mut self) {
        if self.overlay.is_none()
            && let Some(q) = self.questions.pop_front()
        {
            self.overlay = Some(Overlay::Conflict(ConflictView { q, sel: 0, to_all: false }));
        }
    }

    pub(crate) fn conflict_key(&mut self, mut v: ConflictView, k: KeyEvent) {
        if quits(k) {
            self.quit = true;
            return;
        }
        let answer = |choice| Answer { choice, to_all: v.to_all };
        match k.code {
            KeyCode::Enter => {
                let _ = v.q.reply.send(answer(CHOICES[v.sel].0));
                return;
            }
            KeyCode::Esc => {
                let _ = v.q.reply.send(answer(Resolution::Skip));
                return;
            }
            KeyCode::Char('a') => v.to_all = !v.to_all,
            _ => {
                if let Some(d) = step(k) {
                    v.sel = v.sel.saturating_add_signed(d).min(CHOICES.len() - 1);
                }
            }
        }
        self.overlay = Some(Overlay::Conflict(v));
    }

    /// `D`: asks before the selection (else the highlighted row) goes to the Trash.
    pub(crate) fn trash_ask(&mut self, items: Vec<PathBuf>) {
        if !items.is_empty() {
            self.overlay = Some(Overlay::Confirm(ConfirmView { items, trash: false }));
        }
    }

    pub(crate) fn confirm_key(&mut self, mut v: ConfirmView, k: KeyEvent) {
        if quits(k) {
            self.quit = true;
            return;
        }
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                if v.trash {
                    self.selection.clear();
                    self.jobs.start(Job::Trash { items: v.items });
                }
                return;
            }
            _ => {
                if let Some(d) = step(k) {
                    v.trash = d > 0;
                }
            }
        }
        self.overlay = Some(Overlay::Confirm(v));
    }

    /// The one item a one-item verb acts on: the selection if it holds one, else the highlighted
    /// row. A bigger selection is refused, saying so.
    fn one_target(&mut self, verb: &str) -> Option<PathBuf> {
        let t = self.targets();
        match t.as_slice() {
            [one] => Some(one.clone()),
            [] => None,
            v => {
                self.message = Some(format!("{verb} works on one item: {} are selected", v.len()));
                None
            }
        }
    }

    /// `r`: names the item afresh, in place.
    pub(crate) fn rename_ask(&mut self, path: Option<PathBuf>) {
        let Some(path) = path.or_else(|| self.one_target("Rename")) else { return };
        let text = name(&path);
        self.overlay = Some(Overlay::Prompt(PromptView { path, title: "Rename".into(), text }));
    }

    /// `n` / New file: makes "untitled folder" (or "untitled") in the folder you're in, then
    /// names it. Esc keeps the placeholder name, as Finder does.
    pub(crate) fn new_item(&mut self, folder: bool) {
        let base = if folder { "untitled folder" } else { "untitled" };
        let path = std::iter::once(self.cwd.join(base))
            .chain((2..).map(|n| self.cwd.join(format!("{base} {n}"))))
            .find(|p| self.fs.stat(p).is_none())
            .expect("some name is free");
        let made = if folder { self.fs.create_dir(&path) } else { self.fs.create_file(&path) };
        if let Err(e) = made {
            self.message = Some(format!("Couldn't make {base}: {e}"));
            return;
        }
        self.show_named(&path);
        let title = if folder { "New folder" } else { "New file" }.into();
        self.overlay = Some(Overlay::Prompt(PromptView { text: name(&path), path, title }));
    }

    /// Highlights `path` in its folder once the folder lists afresh.
    fn show_named(&mut self, path: &Path) {
        if let (Some(dir), Some(n)) = (path.parent(), path.file_name()) {
            self.mark(dir, &n.to_string_lossy());
            self.relist(dir);
        }
    }

    pub(crate) fn prompt_key(&mut self, mut v: PromptView, k: KeyEvent) {
        if quits(k) {
            self.quit = true;
            return;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                if self.rename_to(&v) {
                    return;
                }
            }
            KeyCode::Backspace => {
                v.text.pop();
            }
            KeyCode::Char('u') if ctrl => v.text.clear(),
            KeyCode::Char(c) if !ctrl => v.text.push(c),
            _ => {}
        }
        self.overlay = Some(Overlay::Prompt(v));
    }

    /// Renames the prompt's item to its text. False keeps the prompt open (a name taken or not
    /// allowed), with the status line saying why.
    fn rename_to(&mut self, v: &PromptView) -> bool {
        let new = v.text.trim();
        let old = name(&v.path);
        if new.is_empty() || new == old {
            return true;
        }
        if new.contains('/') || new == "." || new == ".." {
            self.message = Some(format!("A name can't be {new:?} or hold a /"));
            return false;
        }
        let to = v.path.with_file_name(new);
        match self.fs.rename(&v.path, &to) {
            Ok(()) => {
                self.selection.renamed(&v.path, &to);
                self.show_named(&to);
                self.message = Some(format!("Renamed {old} to {new}"));
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.message = Some(format!("{new} is taken here"));
                false
            }
            Err(e) => {
                self.message = Some(format!("Couldn't rename {old}: {e}"));
                true
            }
        }
    }

    /// `e`: asks the terminal loop to open the file in `$EDITOR` (`take_edit`). A folder, a cloud
    /// placeholder (the editor's read would fail under the I/O guard) and a multi-selection are
    /// refused.
    pub(crate) fn edit(&mut self, path: Option<PathBuf>) {
        let Some(path) = path.or_else(|| self.one_target("Edit")) else { return };
        let n = name(&path);
        match self.fs.stat(&path) {
            Some(e) if e.is_dir() => self.message = Some(format!("{n} is a folder: e edits a file")),
            Some(e) if e.dataless => {
                self.message = Some(format!("{n} is online only: download it first (Enter › Download)"))
            }
            Some(_) => self.editing = Some(path),
            None => {}
        }
    }

    /// The file `e` asked to edit, taken by the terminal loop, which suspends the TUI for it.
    pub fn take_edit(&mut self) -> Option<PathBuf> {
        self.editing.take()
    }

    /// Back from the editor: the file and its folder are looked at afresh, the cursor where it was.
    pub fn edited(&mut self, path: &Path) {
        self.forget_look(path);
        if let Some(dir) = path.parent() {
            self.relist(dir);
        }
    }
}
