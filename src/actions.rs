//! The one table of actions. Key bindings, the help panel and the Enter menu's key labels are all
//! read from `ACTIONS`, so they cannot disagree. Keys follow the shared keymap contract (the author's notes
//! ADR `2026-12-04_terminal-keymap-contract`; the app layer is in `docs/keymap.md`). A universal
//! key a ticket hasn't built yet is simply absent: absent keys do nothing. `d` stays unbound.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use strum::EnumIter;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

const fn plain(code: KeyCode) -> Key {
    Key { code, mods: KeyModifiers::NONE }
}
const fn ch(c: char) -> Key {
    plain(KeyCode::Char(c))
}
const fn ctrl(c: char) -> Key {
    Key { code: KeyCode::Char(c), mods: KeyModifiers::CONTROL }
}
const fn shift(code: KeyCode) -> Key {
    Key { code, mods: KeyModifiers::SHIFT }
}

pub struct ActionDef {
    pub action: Action,
    pub name: &'static str,
    pub group: &'static str,
    /// Empty for an action reached only from the Enter menu.
    pub keys: &'static [Key],
    /// Its row's label in the Enter menu (`menu::ITEM_MENU`), when shorter than `name`.
    pub label: &'static str,
}

const fn def(action: Action, name: &'static str, group: &'static str, keys: &'static [Key]) -> ActionDef {
    ActionDef { action, name, group, keys, label: "" }
}

impl ActionDef {
    /// The action's row in the Enter menu reads `label`, not `name`.
    const fn menu(self, label: &'static str) -> ActionDef {
        ActionDef { label, ..self }
    }
}

const FAVORITE_KEYS: &[Key] = &[ch('1'), ch('2'), ch('3'), ch('4'), ch('5'), ch('6'), ch('7'), ch('8'), ch('9')];

/// Which favorite a digit key names, 1–9.
pub fn favorite_of(k: KeyEvent) -> Option<usize> {
    let key = normalise(k);
    FAVORITE_KEYS.iter().position(|f| *f == key).map(|i| i + 1)
}

use Action::*;
pub const ACTIONS: &[ActionDef] = &[
    def(Up, "Move up", "Move", &[ch('k'), plain(KeyCode::Up)]),
    def(Down, "Move down", "Move", &[ch('j'), plain(KeyCode::Down)]),
    def(Parent, "Up to the parent folder", "Move", &[ch('h'), plain(KeyCode::Left), plain(KeyCode::Backspace)]),
    def(Enter, "Into the folder (follows a symlink)", "Move", &[ch('l'), plain(KeyCode::Right)]).menu("Go in"),
    def(Top, "Top", "Move", &[ch('g'), plain(KeyCode::Home)]),
    def(Bottom, "Bottom", "Move", &[ch('G'), plain(KeyCode::End)]),
    def(HalfDown, "Half a page down", "Move", &[ctrl('d'), plain(KeyCode::PageDown)]),
    def(HalfUp, "Half a page up", "Move", &[ctrl('u'), plain(KeyCode::PageUp)]),
    def(HistoryBack, "Back to the previous folder", "Move", &[ch('H')]),
    def(HistoryForward, "Forward again", "Move", &[ch('L')]),
    def(Menu, "Menu: the item's actions (on an empty folder, the folder's)", "Item", &[plain(KeyCode::Enter)]),
    def(OpenDefault, "Open with the default app", "Item", &[ch('o')]).menu("Open"),
    def(Reveal, "Reveal in Finder", "Item", &[ch('O')]),
    def(OpenWith, "Open with…", "Item", &[]),
    def(QuickLook, "Quick Look", "Item", &[]),
    def(Select, "Select / unselect, move down; sets the range anchor", "Select", &[ch(' ')]),
    def(SelectRange, "Select from the anchor to here", "Select", &[shift(KeyCode::Char(' '))]),
    def(SelectDown, "Select and move down", "Select", &[ch('J'), shift(KeyCode::Down)]),
    def(SelectUp, "Select and move up", "Select", &[ch('K'), shift(KeyCode::Up)]),
    def(SelectAll, "Select all", "Select", &[ch('a')]),
    def(InvertSelection, "Invert the selection", "Select", &[ch('A')]),
    def(Copy, "Copy", "Copy and move", &[ch('c')]),
    def(Cut, "Cut", "Copy and move", &[ch('x')]),
    def(Paste, "Paste here (empty clipboard: move the selection here)", "Copy and move", &[ch('v')]),
    def(PasteInto, "Paste into the highlighted folder", "Copy and move", &[ch('V')]),
    def(CopyPath, "Copy path", "Copy and move", &[ch('C')]),
    def(Rename, "Rename (one item)", "Item", &[ch('r')]).menu("Rename"),
    def(NewFolder, "New folder, then name it", "Item", &[ch('n')]).menu("New folder"),
    def(NewFile, "New file, then name it", "Item", &[]).menu("New file"),
    def(Trash, "Move to the Trash (asks first; Cancel is the default)", "Item", &[ch('D')]).menu("Move to Trash"),
    def(Edit, "Edit in $EDITOR (one file)", "Item", &[ch('e')]).menu("Edit"),
    def(Jobs, "Jobs: running copies and moves (Enter cancels one)", "Copy and move", &[ch('T')]),
    def(Info, "Info in the preview column, and back", "Item", &[ch('i')]),
    def(Download, "Download (a cloud placeholder)", "Item", &[]).menu("Download"),
    def(RemoveDownload, "Remove download (keep it online only)", "Item", &[]).menu("Remove download"),
    def(Favorite, "Favorite 1–9 (set in settings)", "Move", FAVORITE_KEYS),
    def(Filter, "Filter this folder (Enter keeps it, Esc clears it)", "View", &[ch('/')]),
    def(
        Find,
        "Find by name (f again: walk this folder's tree); a typed path jumps there",
        "View",
        &[ch('f'), ctrl('k')],
    ),
    def(SearchContents, "Search the contents of files under this folder", "View", &[ch('F')]),
    def(Sort, "Sort: name, date modified, size, kind", "View", &[ch('t')]),
    def(Hidden, "Show / hide hidden files", "View", &[ch('.')]),
    def(Refresh, "Refresh: list the folders shown again (they also follow the disk)", "View", &[ch('R')]),
    def(Cancel, "Close, then clear the filter, the selection, then the clipboard", "App", &[plain(KeyCode::Esc)]),
    def(ToggleKeys, "Key bar on / off", "App", &[ch('b')]),
    def(Settings, "Settings (favorites)", "App", &[ch(',')]),
    def(Help, "Help (? or Esc closes it)", "App", &[ch('?')]),
    def(Quit, "Quit", "App", &[ch('q'), ctrl('q'), ctrl('c')]),
];

pub fn def_of(a: Action) -> &'static ActionDef {
    ACTIONS.iter().find(|d| d.action == a).expect("every action is in ACTIONS")
}

/// Terminals send Shift with upper-case and symbol characters; the character already says it.
/// With Ctrl the letter is lower-cased (no binding tells Ctrl-Shift apart).
fn normalise(k: KeyEvent) -> Key {
    let mut mods = k.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
    let control = mods.contains(KeyModifiers::CONTROL);
    let code = match k.code {
        // Shift-space is its own key (the range select); the kitty protocol reports it.
        KeyCode::Char(' ') => KeyCode::Char(' '),
        KeyCode::Char(c) => {
            mods.remove(KeyModifiers::SHIFT);
            KeyCode::Char(if control { c.to_ascii_lowercase() } else { c })
        }
        c => c,
    };
    Key { code, mods }
}

pub fn lookup(k: KeyEvent) -> Option<Action> {
    let key = normalise(k);
    ACTIONS.iter().find(|d| d.keys.contains(&key)).map(|d| d.action)
}

pub fn key_label(k: &Key) -> String {
    if k.mods.contains(KeyModifiers::SHIFT) {
        return format!("Shift-{}", key_label(&plain(k.code)));
    }
    match k.code {
        KeyCode::Up => "↑".into(),
        KeyCode::Down => "↓".into(),
        KeyCode::Left => "←".into(),
        KeyCode::Right => "→".into(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::PageUp => "PgUp".into(),
        KeyCode::PageDown => "PgDn".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Char(c) if k.mods.contains(KeyModifiers::CONTROL) => format!("Ctrl-{}", c.to_ascii_uppercase()),
        KeyCode::Char(' ') => "Space".into(),
        KeyCode::Char(c) => c.to_string(),
        other => format!("{other:?}"),
    }
}

/// An action's first key as the key bar shows it: `l`, `D`, `enter`, `esc`.
pub fn bar_key(a: Action) -> String {
    let label = def_of(a).keys.first().map(key_label).unwrap_or_default();
    if label.chars().count() > 1 { label.to_lowercase() } else { label }
}

/// An action's keys as help shows them, else "Enter menu" for a menu-only action.
pub fn keys_label(d: &ActionDef) -> String {
    if d.keys.is_empty() {
        return "Enter menu".into();
    }
    d.keys.iter().map(key_label).collect::<Vec<_>>().join(" ")
}

/// The help panel, grouped.
pub fn help_lines() -> Vec<String> {
    let mut out = Vec::new();
    let mut group = "";
    for d in ACTIONS {
        if d.group != group {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(d.group.to_string());
            group = d.group;
        }
        out.push(format!("  {:<26} {}", keys_label(d), d.name));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use strum::IntoEnumIterator;

    fn ev(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn every_action_has_exactly_one_row_and_no_key_is_bound_twice() {
        for a in Action::iter() {
            assert_eq!(ACTIONS.iter().filter(|d| d.action == a).count(), 1, "{a:?}");
        }
        let mut seen = HashSet::new();
        for d in ACTIONS {
            for k in d.keys {
                assert!(seen.insert(*k), "{} bound twice", key_label(k));
                assert_eq!(lookup(ev(k.code, k.mods)), Some(d.action), "{}", key_label(k));
            }
        }
    }

    #[test]
    fn verbs_are_bare_letters_and_ctrl_is_only_the_escapes() {
        let allowed: HashSet<&str> = ["Ctrl-K", "Ctrl-C", "Ctrl-Q", "Ctrl-D", "Ctrl-U"].into();
        for d in ACTIONS {
            for k in d.keys.iter().filter(|k| k.mods.contains(KeyModifiers::CONTROL)) {
                assert!(allowed.contains(key_label(k).as_str()), "{:?} uses {}", d.action, key_label(k));
            }
        }
        assert_eq!(lookup(ev(KeyCode::Char('d'), KeyModifiers::NONE)), None, "d is left unbound");
        assert_eq!(lookup(ev(KeyCode::Char('?'), KeyModifiers::SHIFT)), Some(Help));
        assert_eq!(lookup(ev(KeyCode::Char('H'), KeyModifiers::SHIFT)), Some(HistoryBack));
        assert_eq!(lookup(ev(KeyCode::Char('C'), KeyModifiers::CONTROL | KeyModifiers::SHIFT)), Some(Quit));
    }

    #[test]
    fn help_lists_every_action_with_its_keys() {
        let help = help_lines();
        for d in ACTIONS {
            let line = help.iter().find(|l| l.ends_with(&format!(" {}", d.name))).expect("in help");
            assert!(line.contains(&keys_label(d)), "{line}");
        }
    }
}
