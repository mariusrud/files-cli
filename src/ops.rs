//! Rename, new folder and file, Trash and edit, and the dialogs they and a paste's name clash open:
//! a name prompt, the Trash confirm (Cancel is the default) and the conflict dialog. Renaming and
//! making an item are single metadata calls through `Fs`; the Trash runs as a job (`jobs.rs`).
//!
//! A paste's name clash arrives from the job's own thread (`jobs::Ask`, built in `App::new`) as a
//! `Question` with a reply channel; the job waits for the answer. Questions queue, and the dialog
//! shows the next one whenever no other overlay is open (`App::ask_next`).

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use tui_story::dialog::{Answer as Said, Choice, Confirm, Prompt, PromptKey, Reply};
use tui_story::ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::actions::ACTIONS;
use crate::app::{App, Overlay};
use crate::jobs::{Answer, Job, Resolution};
use crate::state::tilde;

/// A name clash a job is waiting on.
pub struct Question {
    pub item: PathBuf,
    pub taken: PathBuf,
    pub reply: Sender<Answer>,
}

/// The conflict dialog: the question and its buttons (`CHOICES`), and "apply to all" (`a`).
pub struct ConflictView {
    pub q: Question,
    pub choice: Choice,
    pub to_all: bool,
}

/// The dialog's choices, in order; the first is the default.
pub const CHOICES: &[(Resolution, &str)] =
    &[(Resolution::KeepBoth, "Keep both"), (Resolution::Replace, "Replace"), (Resolution::Skip, "Skip")];

impl ConflictView {
    fn new(q: Question) -> ConflictView {
        let name = name(&q.taken);
        let dir = q.taken.parent().map(tilde).unwrap_or_default();
        let labels: Vec<&str> = CHOICES.iter().map(|(_, l)| *l).collect();
        let text = vec![format!("{name} is already in {dir}."), String::new()];
        let mut v = ConflictView { choice: Choice::new("Name taken", text, &labels), q, to_all: false };
        v.mark();
        v
    }

    /// The "apply to all" line, ticked or not.
    fn mark(&mut self) {
        let mark = if self.to_all { "[x]" } else { "[ ]" };
        self.choice.text[1] = format!("{mark} Apply to all (a)");
    }
}

/// `D`'s confirm: what goes, asked by a destructive confirm (Cancel is the default).
pub struct ConfirmView {
    pub items: Vec<PathBuf>,
    pub confirm: Confirm,
}

/// Naming an item: rename, or a new folder or file just made under a placeholder name.
pub struct PromptView {
    pub path: PathBuf,
    pub prompt: Prompt,
}

impl ConfirmView {
    fn new(items: Vec<PathBuf>) -> ConfirmView {
        let question = match items.as_slice() {
            [one] => format!("Move {} to the Trash?", name(one)),
            v => format!("Move {} items to the Trash?", v.len()),
        };
        let mut confirm = Confirm::destructive("Trash", question, "Move to Trash");
        confirm.choice.text.push("Finder's Put Back can restore it.".into());
        ConfirmView { items, confirm }
    }
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

impl App {
    /// Shows the next waiting name clash, unless another overlay is open.
    pub(crate) fn ask_next(&mut self) {
        if self.overlay.is_none()
            && let Some(q) = self.questions.pop_front()
        {
            self.overlay = Some(Overlay::Conflict(ConflictView::new(q)));
        }
    }

    pub(crate) fn conflict_key(&mut self, mut v: ConflictView, k: KeyEvent) {
        let answer = |choice| Answer { choice, to_all: v.to_all };
        match v.choice.key(ACTIONS, k) {
            Reply::Pick(i) => {
                let _ = v.q.reply.send(answer(CHOICES[i].0));
                return;
            }
            Reply::Cancel => {
                let _ = v.q.reply.send(answer(Resolution::Skip));
                return;
            }
            Reply::Quit => {
                self.quit = true;
                return;
            }
            Reply::Unhandled if k.code == KeyCode::Char('a') => {
                v.to_all = !v.to_all;
                v.mark();
            }
            Reply::Stay | Reply::Unhandled => {}
        }
        self.overlay = Some(Overlay::Conflict(v));
    }

    /// `D`: asks before the selection (else the highlighted row) goes to the Trash.
    pub(crate) fn trash_ask(&mut self, items: Vec<PathBuf>) {
        if !items.is_empty() {
            self.overlay = Some(Overlay::Confirm(ConfirmView::new(items)));
        }
    }

    pub(crate) fn confirm_key(&mut self, mut v: ConfirmView, k: KeyEvent) {
        match v.confirm.key(ACTIONS, k) {
            Said::Yes => {
                self.selection.clear();
                self.jobs.start(Job::Trash { items: v.items });
                return;
            }
            Said::No => return,
            Said::Quit => {
                self.quit = true;
                return;
            }
            Said::Stay => {}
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
                self.status.info(format!("{verb} works on one item: {} are selected", v.len()));
                None
            }
        }
    }

    /// `r`: names the item afresh, in place.
    pub(crate) fn rename_ask(&mut self, path: Option<PathBuf>) {
        let Some(path) = path.or_else(|| self.one_target("Rename")) else { return };
        let prompt = Prompt::new("Rename", name(&path));
        self.overlay = Some(Overlay::Prompt(PromptView { path, prompt }));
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
            self.status.error(format!("Couldn't make {base}: {e}"));
            return;
        }
        self.show_named(&path);
        let title = if folder { "New folder" } else { "New file" };
        self.overlay = Some(Overlay::Prompt(PromptView { prompt: Prompt::new(title, name(&path)), path }));
    }

    /// Highlights `path` in its folder once the folder lists afresh.
    fn show_named(&mut self, path: &Path) {
        if let (Some(dir), Some(n)) = (path.parent(), path.file_name()) {
            self.mark(dir, &n.to_string_lossy());
            self.relist(dir);
        }
    }

    pub(crate) fn prompt_key(&mut self, mut v: PromptView, k: KeyEvent) {
        match v.prompt.key(ACTIONS, k) {
            PromptKey::Cancel => return,
            PromptKey::Quit => {
                self.quit = true;
                return;
            }
            PromptKey::Submit if self.rename_to(&v) => return,
            PromptKey::Submit | PromptKey::Stay => self.copy_from(&mut v.prompt.field),
        }
        self.overlay = Some(Overlay::Prompt(v));
    }

    /// Renames the prompt's item to its text. False keeps the prompt open (a name taken or not
    /// allowed), with the status line saying why.
    fn rename_to(&mut self, v: &PromptView) -> bool {
        let new = v.prompt.field.as_str().trim();
        let old = name(&v.path);
        if new.is_empty() || new == old {
            return true;
        }
        if new.contains('/') || new == "." || new == ".." {
            self.status.error(format!("A name can't be {new:?} or hold a /"));
            return false;
        }
        let to = v.path.with_file_name(new);
        match self.fs.rename(&v.path, &to) {
            Ok(()) => {
                self.selection.renamed(&v.path, &to);
                self.show_named(&to);
                self.status.info(format!("Renamed {old} to {new}"));
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                self.status.error(format!("{new} is taken here"));
                false
            }
            Err(e) => {
                self.status.error(format!("Couldn't rename {old}: {e}"));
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
            Some(e) if e.is_dir() => self.status.info(format!("{n} is a folder: e edits a file")),
            Some(e) if e.dataless => {
                self.status.info(format!("{n} is online only: download it first (Enter › Download)"))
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
