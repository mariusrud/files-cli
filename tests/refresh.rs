//! Live refresh (ticket 08): visible folders follow the disk within 1 s, the cursor stays on its
//! item, and `R` lists again at once. The watcher is real (FSEvents on the scratch tree).

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use files::fs::Change;

use common::*;

/// Polls the app (as the terminal loop does) until `done` holds, failing after 1 s.
fn within_a_second(h: &mut Harness, what: &str, done: impl Fn(&mut Harness) -> bool) {
    let t = Instant::now();
    while !done(h) {
        assert!(t.elapsed() < Duration::from_secs(1), "{what} not seen within 1 s:\n{}", h.screen());
        h.app.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Waits for the watch to cover the folders on screen. Starting or moving it takes a moment,
/// longer while fseventsd is busy; a change made before it is live is caught by the listing
/// that follows (`tests/refresh.rs::a_change_before_the_watch_is_live_still_shows`).
fn live(h: &mut Harness) {
    h.until("the watch to cover the visible folders", |h| h.app.watching());
}

fn shows(h: &Harness, dir: &str, name: &str) -> bool {
    h.app.entries(&h.root.join(dir)).iter().any(|e| e.name == name)
}

#[test]
fn a_file_created_removed_and_renamed_elsewhere_shows_and_the_cursor_stays_on_its_item() {
    let mut h = harness(sample, "");
    h.keys([ch('G')]);
    assert_eq!(h.selected(), "zeta.txt");
    live(&mut h);

    std::fs::write(h.root.join("aaa.txt"), "new").unwrap();
    within_a_second(&mut h, "a created file", |h| shows(h, "", "aaa.txt"));
    assert_eq!(h.selected(), "zeta.txt", "the cursor follows its item, not its row");

    std::fs::rename(h.root.join("notes.md"), h.root.join("renamed.md")).unwrap();
    within_a_second(&mut h, "a renamed file", |h| shows(h, "", "renamed.md") && !shows(h, "", "notes.md"));
    assert_eq!(h.selected(), "zeta.txt");

    std::fs::remove_file(h.root.join("aaa.txt")).unwrap();
    within_a_second(&mut h, "a removed file", |h| !shows(h, "", "aaa.txt"));
    assert_eq!(h.selected(), "zeta.txt");
}

#[test]
fn the_parent_and_the_previewed_folder_follow_the_disk_too() {
    let mut h = harness(sample, "alpha");
    // Parent: the scratch root. Preview: alpha/inner (the first row).
    assert_eq!(h.selected(), "inner");
    live(&mut h);
    std::fs::create_dir(h.root.join("delta")).unwrap();
    std::fs::write(h.root.join("alpha/inner/fresh.txt"), "x").unwrap();
    within_a_second(&mut h, "the parent's new folder", |h| shows(h, "", "delta"));
    within_a_second(&mut h, "the preview's new file", |h| shows(h, "alpha/inner", "fresh.txt"));
}

#[test]
fn the_watch_follows_the_cursor_to_newly_visible_folders() {
    let mut h = harness(sample, "");
    h.keys([ch('j')]);
    assert_eq!(h.selected(), "beta");
    live(&mut h);
    std::fs::write(h.root.join("beta/later.txt"), "x").unwrap();
    within_a_second(&mut h, "a file in the folder the cursor moved onto", |h| shows(h, "beta", "later.txt"));
    // Into beta: now it is the current folder, and alpha is no longer shown.
    h.keys([ch('l')]);
    live(&mut h);
    std::fs::write(h.root.join("beta/again.txt"), "x").unwrap();
    within_a_second(&mut h, "a file in the folder gone into", |h| shows(h, "beta", "again.txt"));
}

#[test]
fn a_vanished_folder_falls_back_to_its_nearest_parent_without_a_key() {
    let mut h = harness(sample, "alpha/inner");
    live(&mut h);
    std::fs::remove_dir_all(h.root.join("alpha")).unwrap();
    within_a_second(&mut h, "the fall back", |h| h.at().is_empty());
    assert!(h.screen().contains("is gone"));
}

#[test]
fn a_changed_file_is_previewed_afresh() {
    let mut h = harness(sample, "");
    h.keys([ch('G')]);
    assert!(h.screen().contains("zeta.txt"));
    live(&mut h);
    std::fs::write(h.root.join("zeta.txt"), "rewritten by another program").unwrap();
    within_a_second(&mut h, "the new preview", |h| h.screen().contains("rewritten by another program"));
}

#[test]
fn a_change_before_the_watch_is_live_still_shows() {
    // Changed between the folder's listing and look and the watch taking hold: FSEvents never
    // reports it, so the watch's word that it now covers the folder must list and look again.
    let mut h = harness_with(sample, "", |f| f.manual_watch.store(true, Ordering::SeqCst));
    h.keys([ch('G')]);
    std::fs::write(h.root.join("zeta.txt"), "rewritten early").unwrap();
    std::fs::write(h.root.join("early.txt"), "x").unwrap();
    assert!(!h.screen().contains("rewritten early"));
    let dirs = h.watch_dirs();
    assert_eq!(dirs, [h.root.parent().unwrap().to_path_buf(), h.root.clone()], "parent and current");
    h.watch_says(Change::Watching(dirs));
    assert!(h.screen().contains("rewritten early"));
    assert!(shows(&h, "", "early.txt"));
    assert!(h.app.watching());
}

#[test]
fn r_lists_the_visible_folders_again_when_the_watch_missed_a_change() {
    let mut h = harness_with(sample, "alpha", |f| f.manual_watch.store(true, Ordering::SeqCst));
    std::fs::write(h.root.join("alpha/missed.txt"), "x").unwrap();
    std::fs::write(h.root.join("top.txt"), "x").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    h.app.poll();
    assert!(!shows(&h, "alpha", "missed.txt"), "the deaf watch saw it");
    h.keys([ch('R')]);
    assert!(shows(&h, "alpha", "missed.txt"));
    assert!(shows(&h, "", "top.txt"));
}
