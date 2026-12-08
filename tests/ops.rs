//! Rename, new folder and file, trash and edit, driven by keys on a scratch folder.

mod common;

use common::*;
use tui_story::ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The status line, on a screen wide enough for the temp folder's long path.
fn status(h: &mut Harness) -> String {
    h.screen_sized(300, 24).lines().rev().nth(1).unwrap().to_string()
}

fn bar(h: &Harness) -> Vec<String> {
    h.bar_keys()
}

fn trashed(h: &Harness) -> Vec<String> {
    h.host().into_iter().filter(|s| s.starts_with("trash:")).collect()
}

#[test]
fn d_asks_first_and_enter_on_the_default_cancel_trashes_nothing() {
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch('D')]); // zeta.txt
    let s = h.screen();
    assert!(s.contains("Move zeta.txt to the Trash?"), "{s}");
    assert_eq!(bar(&h), ["Enter", "←/→", "Esc"], "the dialog's own keys");
    h.keys([key(KeyCode::Enter)]).settle();
    assert!(trashed(&h).is_empty(), "Cancel is the default");
    assert!(h.root.join("zeta.txt").exists());
    assert!(!h.screen().contains("to the Trash?"), "the dialog closed");
    // Esc cancels too.
    h.keys([ch('D'), key(KeyCode::Esc)]).settle();
    assert!(trashed(&h).is_empty());
}

#[test]
fn d_then_move_to_trash_trashes_the_selection() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j'), ch(' '), ch(' ')]); // notes.md, zeta.txt
    h.keys([ch('D')]);
    assert!(h.screen().contains("Move 2 items to the Trash?"), "{}", h.screen());
    h.keys([key(KeyCode::Right), key(KeyCode::Enter)]).settle();
    assert_eq!(trashed(&h), [format!("trash:{}", h.path("notes.md")), format!("trash:{}", h.path("zeta.txt"))]);
    assert!(status(&mut h).contains("Moved 2 items to the Trash"), "{}", status(&mut h));
    assert!(!h.screen().contains("notes.md"), "the listing follows");
    assert!(!status(&mut h).contains("selected"), "the selection went with them");
}

#[test]
fn r_renames_in_place_and_refuses_a_multi_selection() {
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch('r')]); // zeta.txt
    assert!(h.screen().contains("┌ Rename"), "{}", h.screen());
    assert_eq!(bar(&h), ["Enter", "Esc"]);
    h.keys([ctrl('u')]).keys(typed("omega.txt")).keys([key(KeyCode::Enter)]);
    assert!(h.root.join("omega.txt").exists() && !h.root.join("zeta.txt").exists());
    assert_eq!(h.selected(), "omega.txt", "the cursor stays on it");
    assert!(status(&mut h).contains("Renamed zeta.txt to omega.txt"), "{}", status(&mut h));
    // A taken name keeps the prompt open and says so.
    h.keys([ch('r'), ctrl('u')]).keys(typed("notes.md")).keys([key(KeyCode::Enter)]);
    assert!(status(&mut h).contains("notes.md is taken"), "{}", status(&mut h));
    h.keys([key(KeyCode::Esc)]);
    assert!(h.root.join("omega.txt").exists());
    // Two selected: refused.
    h.keys([ch('g'), ch(' '), ch(' '), ch('r')]);
    assert!(status(&mut h).contains("Rename works on one item: 2 are selected"), "{}", status(&mut h));
    assert!(!h.screen().contains("┌ Rename"), "no prompt");
}

/// A pasted name arrives whole, by bracketed paste: its trailing newline is not an Enter, so the
/// prompt stays open for a look before the rename.
#[test]
fn a_pasted_name_with_a_trailing_newline_leaves_rename_open() {
    use files::app::Overlay;
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch('r'), ctrl('u')]); // zeta.txt
    h.paste("omega.txt\n");
    match &h.app.overlay {
        Some(Overlay::Prompt(v)) => assert_eq!(v.prompt.field.as_str(), "omega.txt"),
        other => panic!("the prompt closed: {}", other.is_some()),
    }
    assert!(h.root.join("zeta.txt").exists(), "nothing renamed yet");
    h.keys([key(KeyCode::Enter)]);
    assert!(h.root.join("omega.txt").exists() && !h.root.join("zeta.txt").exists());
}

#[test]
fn rename_edits_inside_the_name_with_option_and_cmd_arrows() {
    let alt = |c| KeyEvent::new(c, KeyModifiers::ALT);
    let cmd = |c| KeyEvent::new(c, KeyModifiers::SUPER);
    let mut h = harness(|r| tree(r, &["2026-11-27_GigLive_Reel3_v2.mp4"]), "");
    h.keys([ch('r')]);
    // Every non-letter parts words (tui-story's rule): Option-Left twice lands before "v2",
    // Option-Right after it; three Lefts back to after "Reel3", fix the 3 to a 4.
    let (l, left) = (alt(KeyCode::Left), key(KeyCode::Left));
    h.keys([l, l, alt(KeyCode::Right), left, left, left, key(KeyCode::Backspace), ch('4')]);
    // Cmd-Left, then type in front of the date.
    h.keys([cmd(KeyCode::Left), ch('x'), ch('_')]);
    // Cmd-Right, Option-Backspace takes "mp4", then "mov".
    h.keys([cmd(KeyCode::Right), alt(KeyCode::Backspace)]).keys(typed("mov")).keys([key(KeyCode::Enter)]);
    assert_eq!(h.names(""), ["x_2026-11-27_GigLive_Reel4_v2.mov"]);
}

#[test]
fn n_makes_a_folder_and_goes_straight_into_naming_it() {
    let mut h = harness(sample, "");
    h.keys([ch('n')]);
    assert!(h.root.join("untitled folder").is_dir(), "made at once, as Finder does");
    assert!(h.screen().contains("New folder"), "{}", h.screen());
    h.keys([ctrl('u')]).keys(typed("drafts")).keys([key(KeyCode::Enter)]);
    assert!(h.root.join("drafts").is_dir() && !h.root.join("untitled folder").exists());
    assert_eq!(h.selected(), "drafts");
    // Esc keeps the placeholder name; the next is numbered.
    h.keys([ch('n'), key(KeyCode::Esc), ch('n'), key(KeyCode::Esc)]);
    assert!(h.root.join("untitled folder").is_dir() && h.root.join("untitled folder 2").is_dir());
}

#[test]
fn new_file_from_the_enter_menu() {
    let mut h = harness(sample, "alpha");
    h.keys([key(KeyCode::Enter)]);
    assert!(h.screen().contains("New file"), "{}", h.screen());
    // By row: to New file, Enter.
    let rows = h.screen().lines().filter(|l| l.contains('│')).map(str::to_string).collect::<Vec<_>>();
    let below = rows.iter().skip_while(|l| !l.contains("Go in")).position(|l| l.contains("New file")).unwrap();
    h.keys(std::iter::repeat_n(ch('j'), below)).keys([key(KeyCode::Enter)]);
    assert!(h.root.join("alpha/untitled").is_file());
    h.keys([ctrl('u')]).keys(typed("todo.txt")).keys([key(KeyCode::Enter)]);
    assert_eq!(h.names("alpha"), ["inner", "one.txt", "todo.txt", "two.txt"]);
    assert_eq!(h.selected(), "todo.txt");
}

#[test]
fn e_hands_one_file_to_the_editor_and_refuses_the_rest() {
    let mut h = harness(|r| tree(r, &["cloud.txt", "notes.md", "sub/"]), "notes.md");
    h.fakes.dataless.lock().unwrap().insert(h.root.join("cloud.txt"));
    h.keys([ch('e')]);
    assert_eq!(h.app.take_edit(), Some(h.root.join("notes.md")), "the terminal loop opens $EDITOR on it");
    assert_eq!(h.app.take_edit(), None, "once");
    h.keys([ch('g'), ch('e')]); // sub/, listed first
    assert!(status(&mut h).contains("sub is a folder"), "{}", status(&mut h));
    h.keys([ch('j'), ch('e')]); // cloud.txt
    assert!(status(&mut h).contains("cloud.txt is online only"), "{}", status(&mut h));
    h.keys([ch(' '), ch(' '), ch('e')]);
    assert!(status(&mut h).contains("Edit works on one item: 2 are selected"), "{}", status(&mut h));
    assert_eq!(h.app.take_edit(), None);
}
