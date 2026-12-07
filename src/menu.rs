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

/// Every row an item's menu can hold, in order, with its label. A row's key is its action's
/// first key in `ACTIONS`; rows without one are menu-only.
pub const ITEM_MENU: &[(Action, &str)] = &[
    (Enter, "Go in"),
    (OpenDefault, "Open"),
    (Reveal, "Reveal in Finder"),
    (OpenWith, "Open with…"),
    (Copy, "Copy"),
    (Cut, "Cut"),
    (CopyPath, "Copy path"),
    (Rename, "Rename"),
    (Edit, "Edit"),
    (Trash, "Move to Trash"),
    (NewFolder, "New folder"),
    (NewFile, "New file"),
    (QuickLook, "Quick Look"),
    (Download, "Download"),
    (RemoveDownload, "Remove download"),
];

pub fn label(a: Action) -> &'static str {
    ITEM_MENU.iter().find(|(x, _)| *x == a).map(|(_, l)| *l).unwrap_or(actions::def_of(a).name)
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
            .map(|(a, _)| *a)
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
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match &self.overlay {
            Some(Overlay::Menu(_)) => return vec![("enter", "pick"), ("esc", "close")],
            Some(Overlay::Confirm(_)) => return vec![("enter", "pick"), ("←/→", "choose"), ("esc", "cancel")],
            Some(Overlay::Conflict(v)) => {
                let all = if v.to_all { "just this one" } else { "apply to all" };
                return vec![("enter", "pick"), ("←/→", "choose"), ("a", all), ("esc", "skip")];
            }
            Some(Overlay::Prompt(v)) => {
                return vec![("enter", "save"), ("esc", if v.title == "Rename" { "cancel" } else { "keep name" })];
            }
            Some(Overlay::Help { .. }) => return vec![("esc", "close")],
            Some(Overlay::Jobs { .. }) => return vec![("enter", "cancel job"), ("esc", "close")],
            Some(Overlay::Settings(v)) if v.editing.is_some() => return vec![("enter", "save"), ("esc", "cancel")],
            Some(Overlay::Settings(_)) => return vec![("enter", "edit"), ("esc", "close")],
            Some(Overlay::Find(v)) if v.editing && v.is_path() => return vec![("enter", "go"), ("esc", "close")],
            Some(Overlay::Find(v)) if v.editing => return vec![("enter", "search"), ("esc", "close")],
            Some(Overlay::Find(v)) => {
                let mut h = vec![("enter", "jump")];
                if v.mode == crate::find::Mode::Spotlight {
                    h.push(("f", "walk this tree"));
                }
                h.extend([("backspace", "edit"), ("esc", "close")]);
                return h;
            }
            None if self.filtering => return vec![("enter", "keep filter"), ("esc", "clear filter")],
            None => {}
        }
        let mut h: Vec<(&str, &str)> = Vec::new();
        if self.selected().is_some_and(|e| e.is_dir()) {
            h.push(("l", "go in"));
        }
        h.push(("enter", "more"));
        let on_dir = self.selected().is_some_and(|e| e.is_dir());
        let picked = !self.selection.is_empty();
        if self.clipboard.is_some() {
            h.push(("v", "paste"));
            if on_dir {
                h.push(("V", "paste into"));
            }
        } else if picked {
            h.push(("v", "move here"));
        }
        if picked {
            h.extend([("c", "copy"), ("x", "cut")]);
        }
        if self.jobs.running().next().is_some() {
            h.push(("T", "jobs"));
        }
        h.push(("f", "find"));
        if !self.filter.is_empty() {
            h.push(("esc", "clear filter"));
        } else if picked || self.clipboard.is_some() {
            h.push(("esc", "clear"));
        }
        if picked {
            h.push(("D", "trash"));
        }
        if self.can_go_up() {
            h.push(("h", "up"));
        }
        if self.has_back() {
            h.push(("H", "back"));
        }
        if self.has_forward() {
            h.push(("L", "forward"));
        }
        h.extend([("o", "open"), ("O", "reveal")]);
        if self.selected().is_some() {
            h.push(("i", if self.info { "preview" } else { "info" }));
        }
        h.push(("q", "quit"));
        h.truncate(7);
        h.push(("?", "keys"));
        h
    }
}
