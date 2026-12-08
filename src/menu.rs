//! Enter's context menu and the key bar's hints. Both follow the keymap contract: Enter is the
//! right-click menu, each row shows its key and that key works inside the menu; the key bar shows
//! at most eight keys, only ones that work where you are.

use std::path::PathBuf;

use ratatui::crossterm::event::KeyEvent;

use crate::actions::{self, Action, Action::*};
use crate::app::{App, Overlay};
use crate::fs::Cloud;

/// The menu on one item: a row, or the open folder itself when it is empty.
pub struct MenuView {
    pub target: PathBuf,
    pub title: String,
    pub rows: Vec<Action>,
    pub sel: usize,
}

/// Every row an item's menu can hold, in order. A row's label and key are its action's in
/// `ACTIONS`: its `label` (else its `name`) and its first key; rows without a key are menu-only.
pub const ITEM_MENU: &[Action] = &[
    Enter,
    OpenDefault,
    Reveal,
    OpenWith,
    Copy,
    Cut,
    CopyPath,
    Rename,
    Edit,
    Trash,
    NewFolder,
    NewFile,
    QuickLook,
    Download,
    RemoveDownload,
];

pub fn label(a: Action) -> &'static str {
    let d = actions::def_of(a);
    if d.label.is_empty() { d.name } else { d.label }
}

impl App {
    /// Enter: the highlighted item's menu, or on an empty folder the folder's own.
    pub(crate) fn open_menu(&mut self) {
        let (target, go_in, item) = match self.selected() {
            Some(e) => (self.cwd.join(&e.name), e.is_dir(), true),
            None => (self.cwd.clone(), false, false),
        };
        let title = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let cloud = self.cloud(&target);
        let rows = ITEM_MENU
            .iter()
            .copied()
            .filter(|a| match a {
                Enter => go_in,
                // The folder's own menu (an empty folder) doesn't rename or trash the folder you're in.
                Rename | Trash => item,
                Edit => item && !go_in,
                Download => cloud == Cloud::Placeholder,
                RemoveDownload => cloud == Cloud::Downloaded,
                _ => true,
            })
            .collect();
        self.overlay = Some(Overlay::Menu(MenuView { target, title, rows, sel: 0 }));
    }

    pub(crate) fn menu_key(&mut self, mut m: MenuView, k: KeyEvent) {
        match actions::lookup(k) {
            Some(Cancel | Parent) => return,
            Some(Quit) => {
                self.quit = true;
                return;
            }
            Some(Up) => m.sel = m.sel.saturating_sub(1),
            Some(Down) => m.sel = (m.sel + 1).min(m.rows.len() - 1),
            Some(Top) => m.sel = 0,
            Some(Bottom) => m.sel = m.rows.len() - 1,
            Some(Menu) => return self.menu_run(&m, m.rows[m.sel]),
            Some(a) if m.rows.contains(&a) => return self.menu_run(&m, a),
            _ => {}
        }
        self.overlay = Some(Overlay::Menu(m));
    }

    fn menu_run(&mut self, m: &MenuView, a: Action) {
        match a {
            // The menu's item is the highlighted row, so going in is `l`.
            Enter => self.run(Enter),
            // The selection, if there is one; else the menu's item.
            Copy | Cut | CopyPath | Rename | Edit | Trash if !self.selection.is_empty() => self.run(a),
            Copy | Cut => self.clip_these(a == Cut, vec![m.target.clone()]),
            CopyPath => self.copy_paths(vec![m.target.clone()]),
            Rename => self.rename_ask(Some(m.target.clone())),
            Edit => self.edit(Some(m.target.clone())),
            Trash => self.trash_ask(vec![m.target.clone()]),
            NewFolder | NewFile => self.run(a),
            _ => self.run_on(a, &m.target),
        }
    }

    /// The key bar: up to seven keys that work where you are, most useful first, then `? keys`.
    /// A key an action owns is read from `ACTIONS` (`actions::bar_key`); only a dialog's or a
    /// text field's own keys are spelled here.
    pub fn hints(&self) -> Vec<(String, &'static str)> {
        let k = |a: Action, what: &'static str| (actions::bar_key(a), what);
        let raw = |key: &str, what: &'static str| (key.to_string(), what);
        match &self.overlay {
            Some(Overlay::Menu(_)) => return vec![k(Menu, "pick"), k(Cancel, "close")],
            Some(Overlay::Confirm(_)) => return vec![raw("enter", "pick"), raw("←/→", "choose"), raw("esc", "cancel")],
            Some(Overlay::Conflict(v)) => {
                let all = if v.to_all { "just this one" } else { "apply to all" };
                return vec![raw("enter", "pick"), raw("←/→", "choose"), raw("a", all), raw("esc", "skip")];
            }
            Some(Overlay::Prompt(v)) => {
                return vec![
                    raw("enter", "save"),
                    raw("esc", if v.title == "Rename" { "cancel" } else { "keep name" }),
                ];
            }
            Some(Overlay::Help { .. }) => return vec![k(Cancel, "close")],
            Some(Overlay::Jobs { .. }) => return vec![k(Menu, "cancel job"), k(Cancel, "close")],
            Some(Overlay::Settings(v)) if v.editing.is_some() => {
                return vec![raw("enter", "save"), raw("esc", "cancel")];
            }
            Some(Overlay::Settings(_)) => return vec![k(Menu, "edit"), k(Cancel, "close")],
            Some(Overlay::Find(v)) if v.editing && v.is_path() => return vec![raw("enter", "go"), raw("esc", "close")],
            Some(Overlay::Find(v)) if v.editing => return vec![raw("enter", "search"), raw("esc", "close")],
            Some(Overlay::Find(v)) => {
                let mut h = vec![k(Menu, "jump")];
                if v.mode == crate::find::Mode::Spotlight {
                    h.push(raw("f", "walk this tree"));
                }
                h.extend([raw("backspace", "edit"), k(Cancel, "close")]);
                return h;
            }
            None if self.filtering => return vec![raw("enter", "keep filter"), raw("esc", "clear filter")],
            None => {}
        }
        let mut h = Vec::new();
        let on_dir = self.selected().is_some_and(|e| e.is_dir());
        if on_dir {
            h.push(k(Enter, "go in"));
        }
        h.push(k(Menu, "more"));
        let picked = !self.selection.is_empty();
        if self.clipboard.is_some() {
            h.push(k(Paste, "paste"));
            if on_dir {
                h.push(k(PasteInto, "paste into"));
            }
        } else if picked {
            h.push(k(Paste, "move here"));
        }
        if picked {
            h.extend([k(Copy, "copy"), k(Cut, "cut")]);
        }
        if self.jobs.running().next().is_some() {
            h.push(k(Jobs, "jobs"));
        }
        h.push(k(Find, "find"));
        if !self.filter.is_empty() {
            h.push(k(Cancel, "clear filter"));
        } else if picked || self.clipboard.is_some() {
            h.push(k(Cancel, "clear"));
        }
        if picked {
            h.push(k(Trash, "trash"));
        }
        if self.can_go_up() {
            h.push(k(Parent, "up"));
        }
        if self.has_back() {
            h.push(k(HistoryBack, "back"));
        }
        if self.has_forward() {
            h.push(k(HistoryForward, "forward"));
        }
        h.extend([k(OpenDefault, "open"), k(Reveal, "reveal")]);
        if self.selected().is_some() {
            h.push(k(Info, if self.info { "preview" } else { "info" }));
        }
        h.push(k(Quit, "quit"));
        h.truncate(7);
        h.push(k(Help, "keys"));
        h
    }
}
