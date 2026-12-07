//! What the listing shows: sort, hidden files, the filter, favorites and settings (ticket 03).

mod common;

use common::*;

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
fn t_cycles_the_sort_with_folders_first_and_the_extra_field_following_it() {
    let mut h = harness(sortable, "");
    assert_eq!(rows(&mut h), ["new", "old", "a.txt", "b.md", "c.txt"]);
    assert_eq!(lines(&mut h)[2], "a.txt", "sorted by name: no extra field");

    h.keys([ch('t')]);
    assert_eq!(rows(&mut h), ["new", "old", "b.md", "c.txt", "a.txt"], "date modified, newest first");
    let l = lines(&mut h);
    assert!(l[0].starts_with("new/") && l[0].contains("2022-04-"), "a folder's date: {l:?}");
    assert!(l[2].contains("2023-11-1"), "b.md's date: {l:?}");

    h.keys([ch('t')]);
    assert_eq!(rows(&mut h), ["new", "old", "a.txt", "c.txt", "b.md"], "size, largest first");
    let l = lines(&mut h);
    assert!(l[2].ends_with("300 B") && l[4].ends_with("3 B"), "{l:?}");
    assert_eq!(l[0], "new/", "a folder has no size");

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
