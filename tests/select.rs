//! Selection, the clipboard and paste, driven by keys on a scratch folder.

mod common;

use common::*;
use ratatui::crossterm::event::KeyCode;

/// The status line, on a screen wide enough for the temp folder's long path.
fn status(h: &mut Harness) -> String {
    let s = h.screen_sized(300, 24);
    s.lines().rev().nth(1).unwrap().to_string()
}

#[test]
fn space_selects_moves_down_and_the_selection_survives_changing_folders() {
    let mut h = harness(sample, "");
    // alpha beta gamma notes.md zeta.txt
    h.keys([ch(' ')]);
    assert_eq!(h.selected(), "beta", "space moves down");
    assert!(status(&mut h).contains("1 selected"), "{}", status(&mut h));
    h.keys([ch('G'), ch(' ')]);
    assert!(status(&mut h).contains("2 selected"));
    // Into alpha and back: the selection is kept, by path.
    h.keys([ch('g'), ch('l'), ch(' ')]);
    assert!(status(&mut h).contains("3 selected"), "{}", status(&mut h));
    h.keys([ch('h')]);
    assert!(status(&mut h).contains("3 selected"));
    // space on a selected row unselects it.
    h.keys([ch('g'), ch(' ')]);
    assert!(status(&mut h).contains("2 selected"), "{}", status(&mut h));
}

#[test]
fn shift_space_selects_from_the_anchor_and_j_k_select_as_they_move() {
    let mut h = harness(sample, "");
    // alpha beta gamma notes.md zeta.txt: anchor on beta, then range to zeta.txt.
    h.keys([ch('j'), ch(' '), ch('G'), shift(KeyCode::Char(' '))]);
    assert!(status(&mut h).contains("4 selected"), "{}", status(&mut h));
    // Back up to alpha: the range runs the other way from the same anchor.
    h.keys([key(KeyCode::Esc), ch('g'), ch('j'), ch(' '), ch('g'), shift(KeyCode::Char(' '))]);
    assert!(status(&mut h).contains("2 selected"), "{}", status(&mut h));
    let mut h = harness(sample, "");
    h.keys([ch('J'), ch('J')]);
    assert_eq!(h.selected(), "gamma");
    assert!(status(&mut h).contains("3 selected"), "{}", status(&mut h));
    h.keys([key(KeyCode::Esc), ch('G'), shift(KeyCode::Up)]);
    assert!(status(&mut h).contains("2 selected"), "{}", status(&mut h));
    h.keys([ch('K')]);
    assert!(status(&mut h).contains("3 selected"), "{}", status(&mut h));
}

#[test]
fn a_selects_all_and_shift_a_inverts() {
    let mut h = harness(sample, "");
    h.keys([ch('a')]);
    assert!(status(&mut h).contains("5 selected"), "{}", status(&mut h));
    h.keys([key(KeyCode::Esc), ch(' '), ch('A')]);
    assert!(status(&mut h).contains("4 selected"), "{}", status(&mut h));
    // Inverting in another folder leaves this folder's selection alone.
    h.keys([ch('g'), ch('l'), ch('A')]);
    assert!(status(&mut h).contains("7 selected"), "{}", status(&mut h));
}

#[test]
fn c_copies_to_the_clipboard_and_v_pastes_a_copy_in_the_background() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j'), ch('c')]); // notes.md
    assert!(status(&mut h).contains("1 copied"), "{}", status(&mut h));
    h.keys([ch('k'), ch('l'), ch('v')]); // into gamma
    h.settle();
    assert_eq!(std::fs::read_to_string(h.root.join("gamma/notes.md")).unwrap(), "notes.md");
    assert!(h.root.join("notes.md").exists(), "a copy leaves the original");
    assert!(h.screen().contains("notes.md"), "gamma's listing shows the copy");
    // A copy stays on the clipboard: paste it again elsewhere.
    assert!(status(&mut h).contains("1 copied"));
    h.keys([ch('h'), ch('k'), ch('l'), ch('v')]); // into beta
    h.settle();
    assert!(h.root.join("beta/notes.md").exists());
}

#[test]
fn x_then_v_moves_and_empties_the_clipboard() {
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch('x')]); // zeta.txt
    assert!(status(&mut h).contains("1 cut"), "{}", status(&mut h));
    h.keys([ch('g'), ch('j'), ch('V')]); // into the highlighted beta, from here
    h.settle();
    assert_eq!(h.names("beta"), ["b.txt", "zeta.txt"]);
    assert!(!h.root.join("zeta.txt").exists());
    assert!(!status(&mut h).contains("cut"), "the clipboard is empty: {}", status(&mut h));
    // An empty clipboard: v does nothing.
    h.keys([ch('l'), ch('v')]);
    h.settle();
    assert_eq!(h.names("beta"), ["b.txt", "zeta.txt"]);
}

#[test]
fn with_an_empty_clipboard_v_moves_the_selection_made_anywhere() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j'), ch(' '), ch(' ')]); // notes.md, zeta.txt
    h.keys([ch('g'), ch('l'), ch(' ')]); // alpha/inner
    h.keys([ch('h'), ch('j'), ch('j'), ch('l'), ch('v')]); // into gamma
    h.settle();
    assert_eq!(h.names("gamma"), ["inner", "notes.md", "zeta.txt"]);
    assert_eq!(h.names("alpha"), ["one.txt", "two.txt"]);
    assert!(!status(&mut h).contains("selected"), "the selection moved: {}", status(&mut h));
    assert!(h.screen().contains("inner/"), "gamma's column shows what arrived");
}

#[test]
fn esc_peels_one_layer_at_a_time() {
    let mut h = harness(sample, "");
    h.keys([ch('c'), ch(' ')]);
    let s = status(&mut h);
    assert!(s.contains("1 copied") && s.contains("1 selected"), "{s}");
    h.keys([ch('?'), key(KeyCode::Esc)]); // the help panel
    assert!(!h.screen().contains("Keys (?"));
    assert!(status(&mut h).contains("1 selected"));
    h.keys([key(KeyCode::Esc)]); // the selection
    let s = status(&mut h);
    assert!(!s.contains("selected") && s.contains("1 copied"), "{s}");
    h.keys([key(KeyCode::Esc)]); // the clipboard
    assert!(!status(&mut h).contains("copied"));
}

#[test]
fn pasting_a_copy_into_its_own_folder_makes_a_name_copy() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j'), ch('c'), ch('v')]); // notes.md, here
    h.settle();
    h.keys([ch('v')]);
    h.settle();
    h.keys([ch('g'), ch('c'), ch('v')]); // alpha/
    h.settle();
    let names = h.names("");
    for n in ["notes.md", "notes copy.md", "notes copy 2.md", "alpha", "alpha copy"] {
        assert!(names.contains(&n.to_string()), "{n} in {names:?}");
    }
    assert_eq!(h.names("alpha copy"), ["inner", "one.txt", "two.txt"]);
    assert_eq!(std::fs::read_to_string(h.root.join("alpha copy/inner/deep.txt")).unwrap(), "alpha/inner/deep.txt");
}

#[test]
fn a_folder_cannot_go_inside_itself() {
    let mut h = harness(sample, "");
    h.keys([ch('x'), ch('l'), ch('l'), ch('v')]); // alpha, into alpha/inner
    h.settle();
    assert!(status(&mut h).contains("Can't put alpha inside itself"), "{}", status(&mut h));
    assert!(status(&mut h).contains("1 cut"), "the clipboard is kept");
    assert_eq!(h.names("alpha/inner"), ["deep.txt"]);
    // Nor into itself by V on its own row.
    h.keys([ch('h'), ch('h'), ch('V')]);
    h.settle();
    assert!(status(&mut h).contains("inside itself"));
    assert_eq!(h.names("alpha"), ["inner", "one.txt", "two.txt"]);
}

#[test]
fn a_paste_onto_a_taken_name_skips_it_for_now() {
    let mut h = harness(|r| tree(r, &["a/same.txt", "a/other.txt", "b/same.txt"]), "a");
    h.keys([ch('a'), ch('c'), ch('h'), ch('j'), ch('V')]);
    h.settle();
    assert_eq!(h.names("b"), ["other.txt", "same.txt"]);
    assert_eq!(std::fs::read_to_string(h.root.join("b/same.txt")).unwrap(), "b/same.txt", "not replaced");
    assert!(status(&mut h).contains("skipped same.txt"), "{}", status(&mut h));
}

#[test]
fn shift_c_copies_the_path_to_the_pasteboard() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('C')]).settle();
    assert_eq!(h.host(), vec![format!("pasteboard:{}", h.path("beta"))]);
    h.keys([ch(' '), ch(' '), ch('C')]).settle();
    assert_eq!(h.host().last().unwrap(), &format!("pasteboard:{}\n{}", h.path("beta"), h.path("gamma")));
}

#[test]
fn shift_c_answers_at_once_while_the_pasteboard_is_slow() {
    use std::time::{Duration, Instant};
    let mut h = harness(sample, "");
    *h.fakes.pasteboard_delay.lock().unwrap() = Duration::from_millis(300);
    h.keys([ch('j')]);
    let t = Instant::now();
    h.keys_now([ch('C')]);
    assert!(t.elapsed() < Duration::from_millis(100), "C waited on the pasteboard: {:?}", t.elapsed());
    assert!(status(&mut h).contains(&format!("Copied {}", h.path("beta"))), "{}", status(&mut h));
    h.settle();
    assert_eq!(h.host(), vec![format!("pasteboard:{}", h.path("beta"))]);
    assert!(status(&mut h).contains("Copied"), "the message stays: {}", status(&mut h));
}

#[test]
fn the_key_bar_offers_the_clipboard_keys_when_they_work() {
    let mut h = harness(sample, "");
    let bar = |h: &Harness| h.app.hints().iter().map(|(k, _)| *k).collect::<Vec<_>>();
    assert!(!bar(&h).contains(&"v") && !bar(&h).contains(&"esc"), "nothing to paste: {:?}", bar(&h));
    h.keys([ch(' ')]);
    let b = bar(&h);
    assert!(b.contains(&"c") && b.contains(&"x") && b.contains(&"v") && b.contains(&"esc"), "{b:?}");
    h.keys([ch('c')]);
    let b = bar(&h);
    assert!(b.contains(&"v") && b.contains(&"V") && !b.contains(&"x"), "{b:?}");
    assert!(b.len() <= 8 && b.last() == Some(&"?"));
    h.keys([ch('G')]);
    assert!(!bar(&h).contains(&"V"), "V needs a highlighted folder");
    h.keys([ch('T')]);
    assert_eq!(bar(&h), ["enter", "esc"]);
}

#[test]
fn the_key_bar_offers_t_while_a_job_runs() {
    let mut h = harness(|r| std::fs::write(r.join("big.bin"), vec![0u8; 4 << 20]).unwrap(), "");
    *h.fakes.chunk_delay.lock().unwrap() = std::time::Duration::from_millis(50);
    h.keys([ch('c'), ch('v')]);
    assert!(h.app.hints().iter().any(|(k, _)| *k == "T"), "{:?}", h.app.hints());
    h.settle();
    assert!(!h.app.hints().iter().any(|(k, _)| *k == "T"));
}

#[test]
fn the_enter_menu_copies_cuts_and_copies_the_path() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j'), key(KeyCode::Enter)]); // notes.md
    let s = h.screen();
    assert!(s.contains("Copy path") && s.contains("Cut"), "{s}");
    h.keys([ch('x')]);
    assert!(status(&mut h).contains("1 cut"));
    // On an empty folder the menu is the folder's own: C copies its path.
    h.keys([ch('k'), ch('l'), key(KeyCode::Enter), ch('C')]).settle();
    assert_eq!(h.host(), vec![format!("pasteboard:{}", h.path("gamma"))]);
}
