//! Find by name, the path jump and content search (ticket 07), driven by keys on a scratch folder.

mod common;

use common::*;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

fn typed(s: &str) -> Vec<KeyEvent> {
    s.chars().map(ch).collect()
}

fn enter() -> KeyEvent {
    key(KeyCode::Enter)
}

#[test]
fn f_finds_by_name_through_spotlight_and_choosing_a_result_jumps_to_it() {
    let mut h = harness(|r| tree(r, &["alpha/inner/report.pdf", "alpha/inner/other.txt", "beta/b.txt"]), "beta");
    h.fakes.spotlight.lock().unwrap().push(h.root.join("alpha/inner/report.pdf"));
    h.keys([ch('f')]).keys(typed("report")).keys([enter()]);
    assert!(h.host().contains(&"spotlight:report".to_string()), "{:?}", h.host());
    let s = h.screen();
    assert!(s.contains("report.pdf"), "{s}");
    h.keys([enter()]);
    assert!(h.app.overlay.is_none(), "the find closes");
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("alpha/inner", "report.pdf"));
    h.keys([ch('H')]);
    assert_eq!(h.at(), "beta", "a jump is a visit: H comes back");
    // ctrl+k is the same find.
    h.keys([ctrl('k')]).keys(typed("report")).keys([enter(), enter()]);
    assert_eq!(h.selected(), "report.pdf");
    // Esc closes without going anywhere.
    h.keys([ch('h'), ch('f'), key(KeyCode::Esc)]);
    assert!(h.app.overlay.is_none());
    assert_eq!(h.at(), "alpha");
}

#[test]
fn a_typed_path_jumps_straight_there() {
    let mut h = harness(sample, "");
    // An absolute path to a file: its folder, with it highlighted.
    let two = h.path("alpha/two.txt");
    h.keys([ch('f')]).keys(typed(&two)).keys([enter()]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("alpha", "two.txt"));
    assert!(!h.host().iter().any(|x| x.starts_with("spotlight:")), "a path is not a search");
    // A `~` path to a folder: into it.
    h.keys([ch('f')]).keys(typed("~/Library")).keys([enter()]);
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(h.app.cwd, home.join("Library"));
    // A missing path says so and stays.
    h.keys([ch('f')]).keys(typed("~/no/such/place")).keys([enter()]);
    assert_eq!(h.app.cwd, home.join("Library"));
    assert!(h.screen().contains("No such"), "{}", h.screen());
}

#[test]
fn f_again_walks_this_folders_tree_and_finds_a_dotfile_spotlight_lacks() {
    let mut h = harness(|r| tree(r, &["alpha/.secret-notes", "alpha/inner/x.txt", "beta/"]), "");
    h.keys([ch('f')]).keys(typed("secret")).keys([enter()]);
    assert!(h.screen().contains("No matches"), "spotlight has nothing:\n{}", h.screen());
    h.keys([ch('f')]);
    let s = h.screen();
    assert!(s.contains("alpha/.secret-notes"), "{s}");
    h.keys([enter()]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("alpha", ".secret-notes"), "shown, hidden files on");
}

#[test]
fn shift_f_searches_contents_and_jumps_to_the_file() {
    let mut h = harness(
        |r| {
            sample(r);
            std::fs::write(r.join("alpha/inner/deep.txt"), "one\nthe needle is here\n").unwrap();
        },
        "",
    );
    h.keys([ch('F')]).keys(typed("needle")).keys([enter()]);
    let s = h.screen();
    assert!(s.contains("alpha/inner/deep.txt") && s.contains("the needle is here"), "{s}");
    h.keys([enter()]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("alpha/inner", "deep.txt"));
}

#[test]
fn shift_f_never_reads_a_placeholder() {
    let mut h = harness(|r| tree(r, &["drive/cloud.txt", "drive/local.txt"]), "");
    std::fs::write(h.root.join("drive/cloud.txt"), "needle in the cloud").unwrap();
    std::fs::write(h.root.join("drive/local.txt"), "needle at home").unwrap();
    let cloud = h.root.join("drive/cloud.txt");
    h.fakes.dataless.lock().unwrap().insert(cloud.clone());
    h.keys([ch('F')]).keys(typed("needle")).keys([enter()]);
    let s = h.screen();
    assert!(s.contains("1 found") && s.contains("drive/local.txt:1") && !s.contains("cloud.txt:"), "{s}");
    assert!(!s.contains("os error"), "the placeholder's error is dropped: {s}");
    assert!(!h.fakes.reads.lock().unwrap().contains(&cloud), "{:?}", h.fakes.reads.lock().unwrap());
}

#[test]
fn the_key_bar_shows_find_and_the_finds_own_keys() {
    let mut h = harness(sample, "");
    assert!(h.app.hints().contains(&("f", "find")), "{:?}", h.app.hints());
    h.keys([ch('f')]);
    assert_eq!(h.app.hints(), [("enter", "search"), ("esc", "close")]);
    h.keys(typed("zzz")).keys([enter()]);
    assert!(h.app.hints().contains(&("f", "walk this tree")), "{:?}", h.app.hints());
}
