//! The one table of actions, as `tui-story` rows: key bindings, the help panel, the Enter menu's
//! labels and keys and the key bar are all read from `ACTIONS`, so they cannot disagree. A row is a
//! universal verb of the keymap contract (ADR `2026-12-04_terminal-keymap-contract`), whose
//! keys come from `tui_story::keys::Universal`, or one of files' own verbs on the letters the ADR
//! reserves (the app layer is in `docs/keymap.md`). The contract test below checks the table.
//! `d` stays unbound.

use strum::EnumIter;
use tui_story::keys::{Key, Row, Universal as U, normalise};
use tui_story::ratatui::crossterm::event::{KeyCode, KeyEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, EnumIter)]
pub enum Action {
    Up,
    Down,
    Parent,
    Enter,
    Top,
    Bottom,
    HalfDown,
    HalfUp,
    Menu,
    Cancel,
    HistoryBack,
    HistoryForward,
    OpenDefault,
    Reveal,
    OpenWith,
    QuickLook,
    Select,
    SelectRange,
    SelectDown,
    SelectUp,
    SelectAll,
    InvertSelection,
    Copy,
    Cut,
    Paste,
    PasteInto,
    CopyPath,
    Rename,
    NewFolder,
    NewFile,
    Trash,
    Edit,
    Jobs,
    Info,
    Download,
    RemoveDownload,
    Favorite,
    Filter,
    Find,
    SearchContents,
    Sort,
    Hidden,
    Refresh,
    ToggleKeys,
    Settings,
    Help,
    Quit,
}

const FAVORITE_KEYS: &[Key] = &[
    Key::ch('1'),
    Key::ch('2'),
    Key::ch('3'),
    Key::ch('4'),
    Key::ch('5'),
    Key::ch('6'),
    Key::ch('7'),
    Key::ch('8'),
    Key::ch('9'),
];

/// Which favorite a digit key names, 1–9.
pub fn favorite_of(k: KeyEvent) -> Option<usize> {
    let key = normalise(k);
    FAVORITE_KEYS.iter().position(|f| *f == key).map(|i| i + 1)
}

use Action::*;
const fn uni(a: Action, verb: U, label: &'static str, group: &'static str) -> Row<Action> {
    Row::universal(a, verb, label, group)
}
const fn own(a: Action, keys: &'static [Key], label: &'static str, group: &'static str) -> Row<Action> {
    Row::app(a, keys, label, group)
}

pub const ACTIONS: &[Row<Action>] = &[
    uni(Up, U::Up, "Move up", "Move"),
    uni(Down, U::Down, "Move down", "Move"),
    uni(Parent, U::Parent, "Up to the parent folder", "Move").also(&[Key::plain(KeyCode::Backspace)]),
    uni(Enter, U::Into, "Into the folder (follows a symlink)", "Move").menu("Go in"),
    uni(Top, U::Top, "Top", "Move").also(&[Key::plain(KeyCode::Home)]),
    uni(Bottom, U::Bottom, "Bottom", "Move").also(&[Key::plain(KeyCode::End)]),
    uni(HalfDown, U::HalfDown, "Half a page down", "Move").also(&[Key::plain(KeyCode::PageDown)]),
    uni(HalfUp, U::HalfUp, "Half a page up", "Move").also(&[Key::plain(KeyCode::PageUp)]),
    own(HistoryBack, &[Key::ch('H')], "Back to the previous folder", "Move"),
    own(HistoryForward, &[Key::ch('L')], "Forward again", "Move"),
    uni(Menu, U::Menu, "Menu: the item's actions (on an empty folder, the folder's)", "Item"),
    uni(OpenDefault, U::Open, "Open with the default app", "Item").menu("Open"),
    uni(Reveal, U::OpenElsewhere, "Reveal in Finder", "Item"),
    own(OpenWith, &[], "Open with…", "Item"),
    own(QuickLook, &[], "Quick Look", "Item"),
    uni(Select, U::Select, "Select / unselect, move down; sets the range anchor", "Select"),
    uni(SelectRange, U::SelectRange, "Select from the anchor to here", "Select"),
    uni(SelectDown, U::SelectDown, "Select and move down", "Select"),
    uni(SelectUp, U::SelectUp, "Select and move up", "Select"),
    uni(SelectAll, U::SelectAll, "Select all", "Select"),
    uni(InvertSelection, U::InvertSelection, "Invert the selection", "Select"),
    uni(Copy, U::Copy, "Copy", "Copy and move"),
    uni(Cut, U::Cut, "Cut", "Copy and move"),
    uni(Paste, U::Paste, "Paste here (empty clipboard: move the selection here)", "Copy and move"),
    uni(PasteInto, U::PasteInto, "Paste into the highlighted folder", "Copy and move"),
    uni(CopyPath, U::CopyLink, "Copy path", "Copy and move"),
    uni(Rename, U::Rename, "Rename (one item)", "Item").menu("Rename"),
    uni(NewFolder, U::New, "New folder, then name it", "Item").menu("New folder"),
    own(NewFile, &[], "New file, then name it", "Item").menu("New file"),
    uni(Trash, U::Delete, "Move to the Trash (asks first; Cancel is the default)", "Item").menu("Move to Trash"),
    own(Edit, &[Key::ch('e')], "Edit in $EDITOR (one file)", "Item").menu("Edit"),
    own(Jobs, &[Key::ch('T')], "Jobs: running copies and moves (Enter cancels one)", "Copy and move"),
    uni(Info, U::Info, "Info in the preview column, and back", "Item"),
    own(Download, &[], "Download (a cloud placeholder)", "Item").menu("Download"),
    own(RemoveDownload, &[], "Remove download (keep it online only)", "Item").menu("Remove download"),
    own(Favorite, FAVORITE_KEYS, "Favorite 1–9 (set in settings)", "Move"),
    uni(Filter, U::Filter, "Filter this folder (Enter keeps it, Esc clears it)", "View"),
    uni(Find, U::Find, "Find by name (f again: walk this folder's tree); a typed path jumps there", "View"),
    uni(SearchContents, U::Search, "Search the contents of files under this folder", "View"),
    uni(Sort, U::Sort, "Sort: name, date modified, size, kind", "View"),
    uni(Hidden, U::Hidden, "Show / hide hidden files", "View"),
    uni(Refresh, U::Refresh, "Refresh: list the folders shown again (they also follow the disk)", "View"),
    uni(Cancel, U::Cancel, "Close, then clear the filter, the selection, then the clipboard", "App"),
    uni(ToggleKeys, U::KeyBar, "Key bar on / off", "App"),
    uni(Settings, U::Settings, "Settings (favorites)", "App"),
    uni(Help, U::Help, "Help (? or Esc closes it)", "App"),
    uni(Quit, U::Quit, "Quit", "App").also(&[Key::ctrl('c')]),
];

/// The action a key is bound to. Every action applies everywhere it can be reached.
pub fn action_of(k: KeyEvent) -> Option<Action> {
    tui_story::keys::lookup(ACTIONS, k, |_| true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use strum::IntoEnumIterator;
    use tui_story::ratatui::crossterm::event::KeyModifiers;

    fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn the_table_keeps_the_keymap_contract() {
        tui_story::contract::check(ACTIONS, &tui_story::help::text(ACTIONS));
    }

    #[test]
    fn every_action_has_exactly_one_row_and_each_key_reaches_it() {
        for a in Action::iter() {
            assert_eq!(ACTIONS.iter().filter(|r| r.action == a).count(), 1, "{a:?}");
        }
        for r in ACTIONS {
            for k in r.keys() {
                assert_eq!(action_of(ev(k.code, k.mods)), Some(r.action), "{k}");
            }
        }
    }

    #[test]
    fn files_own_readings_of_the_keys() {
        assert_eq!(action_of(ev(KeyCode::Char('d'), KeyModifiers::NONE)), None, "d is left unbound");
        assert_eq!(action_of(ev(KeyCode::Char('?'), KeyModifiers::SHIFT)), Some(Help));
        assert_eq!(action_of(ev(KeyCode::Char('H'), KeyModifiers::SHIFT)), Some(HistoryBack));
        assert_eq!(action_of(ev(KeyCode::Char('C'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)), Some(Quit));
        assert_eq!(favorite_of(ev(KeyCode::Char('3'), KeyModifiers::NONE)), Some(3));
    }
}
