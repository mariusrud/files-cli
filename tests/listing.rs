//! What the listing shows: sort, hidden files, the filter, favorites and settings (ticket 03).

mod common;

use common::*;
use tui_story::ratatui::crossterm::event::KeyCode;

/// The current column's rows as drawn, top to bottom: each name without a folder's `/`, then the
/// extra field when the sort shows one. Narrow, so only the current column draws.
fn lines(h: &mut Harness) -> Vec<String> {
    let s = h.screen_sized(50, 30);
    let mut out: Vec<String> = s.lines().map(|l| l.trim_end().to_string()).collect();
    out.truncate(30 - 2); // the status line and the key bar
    out.retain(|l| !l.is_empty());
    out
}

fn rows(h: &mut Harness) -> Vec<String> {
    lines(h).iter().map(|l| l.split("  ").next().unwrap().trim_end_matches('/').to_string()).collect()
}

#[test]
fn names_sort_naturally_with_folders_first() {
    let mut h = harness(|r| tree(r, &["file10", "file2", "File1", "zdir/", "adir10/", "adir9/"]), "");
    assert_eq!(rows(&mut h), ["adir9", "adir10", "zdir", "File1", "file2", "file10"]);
}

/// Two folders and three files whose name, date, size and kind orders all differ.
fn sortable(r: &std::path::Path) {
    use std::time::{Duration, UNIX_EPOCH};
    tree(r, &["new/", "old/"]);
    // name: a b c; date (newest first): b c a; size (largest first): a c b; kind: md before txt.
    let files = [("a.txt", 300, 1_500_000_000u64), ("b.md", 3, 1_700_000_000), ("c.txt", 30, 1_600_000_000)];
    for (name, size, at) in files {
        let f = std::fs::File::create(r.join(name)).unwrap();
        f.set_len(size).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(at)).unwrap();
    }
    for (name, at) in [("old", 1_400_000_000u64), ("new", 1_650_000_000)] {
        std::fs::File::open(r.join(name)).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(at)).unwrap();
    }
}

#[test]
fn t_cycles_the_sort_folders_on_top_only_by_name_and_kind_and_the_extra_field_follows_it() {
    let mut h = harness(sortable, "");
    assert_eq!(rows(&mut h), ["new", "old", "a.txt", "b.md", "c.txt"]);
    assert_eq!(lines(&mut h)[2], "a.txt", "sorted by name: no extra field");

    h.keys([ch('t')]);
    // By date, as Finder does, folders mix in: the newest item comes first, whatever it is.
    assert_eq!(rows(&mut h), ["b.md", "new", "c.txt", "a.txt", "old"], "date modified, newest first");
    let l = lines(&mut h);
    assert!(l[1].starts_with("new/") && l[1].contains("2022-04-"), "a folder's date: {l:?}");
    assert!(l[0].contains("2023-11-1"), "b.md's date: {l:?}");

    h.keys([ch('t')]);
    // By size, folders have none of their own, so they come last.
    assert_eq!(rows(&mut h), ["a.txt", "c.txt", "b.md", "new", "old"], "size, largest first");
    let l = lines(&mut h);
    assert!(l[0].ends_with("300 B") && l[2].ends_with("3 B"), "{l:?}");
    assert_eq!(l[3], "new/", "a folder has no size");

    h.keys([ch('t')]);
    assert_eq!(rows(&mut h), ["new", "old", "b.md", "a.txt", "c.txt"], "kind: by extension");
    assert_eq!(lines(&mut h)[2], "b.md");

    h.keys([ch('t')]);
    assert_eq!(rows(&mut h), ["new", "old", "a.txt", "b.md", "c.txt"], "back to name");
}

#[test]
fn dot_shows_hidden_files_and_sort_and_hidden_survive_a_restart() {
    let mut h = harness(sortable, "");
    tree(&h.root, &[".dotfile", ".config/"]);
    h.keys([ch('l'), ch('h')]); // lists the folder afresh
    assert!(!rows(&mut h).contains(&".dotfile".to_string()), "off by default");
    h.keys([ch('.')]);
    assert_eq!(rows(&mut h), [".config", "new", "old", ".dotfile", "a.txt", "b.md", "c.txt"]);
    h.keys([ch('t')]);
    let mut h = h.restart("");
    let shown = rows(&mut h);
    assert!(shown.contains(&".dotfile".to_string()), "hidden files still shown: {shown:?}");
    assert!(lines(&mut h).iter().any(|l| l.contains("2023-11-1")), "still sorted by date");
    h.keys([ch('.')]);
    assert!(!rows(&mut h).contains(&".dotfile".to_string()));
}

#[test]
fn slash_filters_as_you_type_enter_keeps_it_and_esc_clears_it() {
    let mut h = harness(sample, "");
    h.keys([ch('/')]).keys(typed("TA"));
    assert_eq!(rows(&mut h), ["beta", "zeta.txt"], "case-insensitive, narrowing as you type");
    assert!(h.screen().contains("/TA"), "the filter shows while typed");
    h.keys([key(KeyCode::Backspace)]);
    assert_eq!(rows(&mut h), ["beta", "notes.md", "zeta.txt"]);
    h.keys(typed("q")).keys([key(KeyCode::Enter)]);
    assert!(!h.app.quit, "letters type while filtering");
    assert_eq!(rows(&mut h), ["no match for /Tq"]);
    // `/` again edits the kept filter.
    h.keys([ch('/'), key(KeyCode::Backspace), key(KeyCode::Enter)]);
    // Kept: keys move again, within the filtered rows.
    h.keys([ch('j')]);
    assert_eq!(h.selected(), "notes.md");
    h.keys([key(KeyCode::Esc)]);
    assert_eq!(rows(&mut h), ["alpha", "beta", "gamma", "notes.md", "zeta.txt"]);
    assert_eq!(h.selected(), "notes.md", "the cursor stays on its row");

    // Esc while typing clears too.
    h.keys([ch('/')]).keys(typed("zz")).keys([key(KeyCode::Esc)]);
    assert_eq!(rows(&mut h).len(), 5);
}

#[test]
fn leaving_the_folder_clears_the_filter() {
    let mut h = harness(sample, "");
    h.keys([ch('/')]).keys(typed("alp")).keys([key(KeyCode::Enter)]);
    assert_eq!(rows(&mut h), ["alpha"]);
    h.keys([ch('l')]);
    assert_eq!(rows(&mut h), ["inner", "one.txt", "two.txt"], "not carried into the next folder");
    h.keys([ch('h')]);
    assert_eq!(rows(&mut h), ["alpha", "beta", "gamma", "notes.md", "zeta.txt"]);
}

/// Sets favorite `n` on the settings page, as a person would: `,`, down to its row, Enter, clear
/// the field, type the path, Enter, close.
fn set_favorite(h: &mut Harness, n: usize, path: &str) {
    h.keys([ch(',')]);
    h.keys(std::iter::repeat_n(ch('j'), n - 1));
    h.keys([key(KeyCode::Enter), ctrl('u')]).keys(typed(path)).keys([key(KeyCode::Enter)]);
    h.keys([key(KeyCode::Esc)]);
}

#[test]
fn digits_jump_to_favorites_set_in_settings_and_a_missing_one_does_nothing() {
    let mut h = harness(sample, "alpha/inner");
    let beta = h.path("beta");
    let nope = h.path("nope");
    set_favorite(&mut h, 3, &beta);
    set_favorite(&mut h, 4, &nope);
    assert!(h.app.overlay.is_none(), "settings closed");

    h.keys([ch('4')]);
    assert_eq!(h.at(), "alpha/inner", "a missing favorite does nothing");
    h.keys([ch('3')]);
    assert_eq!(h.at(), "beta");
    h.keys([ch('H')]);
    assert_eq!(h.at(), "alpha/inner", "a jump is a visit: H comes back");

    // Settings are saved at once and read at start; the page marks the missing one.
    let mut h = h.restart("");
    h.keys([ch('3')]);
    assert_eq!(h.at(), "beta");
    h.keys([ch(',')]);
    let s = h.screen();
    let row = |n: &str| s.lines().find(|l| l.contains(&format!(" {n}  "))).unwrap_or_default().to_string();
    assert!(row("4").contains("nope") && row("4").contains("missing"), "{s}");
    assert!(!row("3").contains("missing"), "{s}");
}

#[test]
fn the_key_bar_follows_the_filter_and_settings() {
    let mut h = harness(sample, "");
    let bar = |h: &Harness| h.bar();
    h.keys([ch('/')]);
    assert_eq!(bar(&h), ["Enter keep filter", "Esc clear filter"]);
    h.keys([ch('a'), key(KeyCode::Enter)]);
    assert!(bar(&h).contains(&"Esc clear filter".into()), "a kept filter: esc clears it");
    h.keys([key(KeyCode::Esc)]);
    assert!(!h.bar_keys().contains(&"Esc".into()));
    h.keys([ch(',')]);
    assert_eq!(bar(&h), ["Enter edit", "Esc close"]);
    h.keys([key(KeyCode::Enter)]);
    assert_eq!(bar(&h), ["Enter save", "Esc cancel"]);
}

#[test]
fn a_favorite_being_edited_shows_its_selection_and_cmd_c_copies_it() {
    use tui_story::testing::{KeyModifiers, with};
    let mut h = harness(sample, "");
    let beta = h.path("beta");
    set_favorite(&mut h, 2, &beta);
    h.keys([ch(','), ch('j'), key(KeyCode::Enter)]);
    h.keys([with(KeyCode::Left, KeyModifiers::SUPER | KeyModifiers::SHIFT)]);
    let s = h.drawn(120, 24);
    let at = s.find(" 2  ").expect("the favorite's row");
    let first = tui_story::ratatui::layout::Position::new(at.x + 4, at.y);
    assert_eq!(s.buf[first].bg, Color::DarkGray, "the selection shows");
    h.keys([cmd(KeyCode::Char('c'))]).settle();
    assert_eq!(h.host(), vec![format!("pasteboard:{beta}")]);
    assert!(h.app.overlay.is_some(), "still editing");
}
