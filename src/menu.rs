//! Enter's context menu and the key bar's hints, on `tui-story`'s Enter menu and key bar: Enter is
//! the right-click menu, each row shows its key and that key works inside the menu; the key bar
//! shows at most eight keys, only ones that work where you are.

use std::path::PathBuf;

use tui_story::keybar::{self, Hint};
use tui_story::menu::{Menu, MenuKey};
use tui_story::ratatui::crossterm::event::KeyEvent;

use crate::actions::{ACTIONS, Action, Action::*};
use crate::app::{App, Overlay};
use crate::fs::Cloud;

/// The menu on one item: a row, or the open folder itself when it is empty.
pub struct MenuView {
    pub target: PathBuf,
    pub menu: Menu<Action>,
}

/// Every row an item's menu can hold, in order. A row's label and key are its action's in
/// `ACTIONS`: its menu label and its first key; rows without a key are menu-only.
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

impl App {
    /// Enter: the highlighted item's menu, or on an empty folder the folder's own.
    pub(crate) fn open_menu(&mut self) {
        let (target, go_in, item) = match self.selected() {
            Some(e) => (self.cwd.join(&e.name), e.is_dir(), true),
            None => (self.cwd.clone(), false, false),
        };
        let title = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        let cloud = self.cloud(&target);
        let rows: Vec<Option<Action>> = ITEM_MENU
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
            .map(Some)
            .collect();
        self.overlay = Some(Overlay::Menu(MenuView { target, menu: Menu::new(title, rows) }));
    }

    pub(crate) fn menu_key(&mut self, mut m: MenuView, k: KeyEvent) {
        match m.menu.key(ACTIONS, k, |_| true) {
            MenuKey::Chose(a) => return self.menu_run(&m, a),
            MenuKey::Close => return,
            MenuKey::Quit => {
                self.quit = true;
                return;
            }
            MenuKey::Stay => {}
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

    /// The key bar: up to seven keys that work where you are, most useful first, then `? keys`
    /// (`tui_story::keybar::hints`). A key an action owns is read from `ACTIONS`; only a dialog's or
    /// a text field's own keys are spelled here.
    pub fn hints(&self) -> Vec<Hint> {
        let k = |a: Action, what: &str| keybar::hints(ACTIONS, |x| x == a, &[(a, what)]).remove(0);
        let raw = Hint::raw;
        match &self.overlay {
            Some(Overlay::Menu(_)) => return vec![k(Menu, "pick"), k(Cancel, "close")],
            Some(Overlay::Confirm(_)) => return vec![raw("Enter", "pick"), raw("←/→", "choose"), raw("Esc", "cancel")],
            Some(Overlay::Conflict(v)) => {
                let all = if v.to_all { "just this one" } else { "apply to all" };
                return vec![raw("Enter", "pick"), raw("←/→", "choose"), raw("a", all), raw("Esc", "skip")];
            }
            Some(Overlay::Prompt(v)) => {
                let esc = if v.prompt.title == "Rename" { "cancel" } else { "keep name" };
                return vec![raw("Enter", "save"), raw("Esc", esc)];
            }
            Some(Overlay::Help(_)) => return vec![k(Cancel, "close")],
            Some(Overlay::Jobs(_)) => return vec![k(Menu, "cancel job"), k(Cancel, "close")],
            Some(Overlay::Settings(v)) if v.editing.is_some() => {
                return vec![raw("Enter", "save"), raw("Esc", "cancel")];
            }
            Some(Overlay::Settings(_)) => return vec![k(Menu, "edit"), k(Cancel, "close")],
            Some(Overlay::Find(v)) if v.editing && v.is_path() => return vec![raw("Enter", "go"), raw("Esc", "close")],
            Some(Overlay::Find(v)) if v.editing => return vec![raw("Enter", "search"), raw("Esc", "close")],
            Some(Overlay::Find(v)) => {
                let mut h = vec![k(Menu, "jump")];
                if v.mode == crate::find::Mode::Spotlight {
                    h.push(raw("f", "walk this tree"));
                }
                h.extend([raw("Backspace", "edit"), k(Cancel, "close")]);
                return h;
            }
            None if self.filtering => return vec![raw("Enter", "keep filter"), raw("Esc", "clear filter")],
            None => {}
        }
        let mut h: Vec<(Action, &str)> = Vec::new();
        let on_dir = self.selected().is_some_and(|e| e.is_dir());
        if on_dir {
            h.push((Enter, "go in"));
        }
        h.push((Menu, "more"));
        let picked = !self.selection.is_empty();
        if self.clipboard.is_some() {
            h.push((Paste, "paste"));
            if on_dir {
                h.push((PasteInto, "paste into"));
            }
        } else if picked {
            h.push((Paste, "move here"));
        }
        if picked {
            h.extend([(Copy, "copy"), (Cut, "cut")]);
        }
        if self.jobs.running().next().is_some() {
            h.push((Jobs, "jobs"));
        }
        h.push((Find, "find"));
        if !self.filter.is_empty() {
            h.push((Cancel, "clear filter"));
        } else if picked || self.clipboard.is_some() {
            h.push((Cancel, "clear"));
        }
        if picked {
            h.push((Trash, "trash"));
        }
        if self.can_go_up() {
            h.push((Parent, "up"));
        }
        if self.has_back() {
            h.push((HistoryBack, "back"));
        }
        if self.has_forward() {
            h.push((HistoryForward, "forward"));
        }
        h.extend([(OpenDefault, "open"), (Reveal, "reveal")]);
        if self.selected().is_some() {
            h.push((Info, if self.info { "preview" } else { "info" }));
        }
        h.push((Quit, "quit"));
        keybar::hints(ACTIONS, |_| true, &h)
    }
}
