//! Browsing, driven by keys on a scratch folder, asserting on what a person would see.

mod common;

use std::time::{Duration, Instant};

use common::*;
use ratatui::crossterm::event::KeyCode;

#[test]
fn opens_on_the_path_in_three_columns() {
    let mut h = harness(sample, "alpha");
    let s = h.screen();
    let first = s.lines().next().unwrap();
    // Parent column: the scratch root, with alpha highlighted; current: alpha; preview: inner/.
    assert!(first.contains("alpha/") && first.contains("inner/") && first.contains("deep.txt"), "{s}");
    assert_eq!(h.selected(), "inner");
    // Folders first, with a trailing slash; dotfiles hidden.
    assert!(!s.contains(".hidden"), "{s}");
    let at = |s: &str, name: &str| s.find(name).unwrap();
    let root = harness(sample, "").screen();
    assert!(at(&root, "gamma/") < at(&root, "notes.md"), "{root}");
}

#[test]
fn arrows_and_hjkl_move_alike() {
    let mut a = harness(sample, "");
    let mut b = harness(sample, "");
    a.keys([key(KeyCode::Down), key(KeyCode::Up), key(KeyCode::Down), key(KeyCode::Right)]);
    b.keys([ch('j'), ch('k'), ch('j'), ch('l')]);
    assert_eq!(a.at(), "beta");
    assert_eq!(b.at(), a.at());
    a.keys([key(KeyCode::Left), key(KeyCode::Down)]);
    b.keys([ch('h'), ch('j')]);
    assert_eq!(a.selected(), "gamma");
    assert_eq!(b.selected(), a.selected());
}

#[test]
fn the_aliases_move_too() {
    let mut h = harness(sample, "");
    // alpha beta gamma notes.md zeta.txt
    h.keys([ch('G')]);
    assert_eq!(h.selected(), "zeta.txt");
    h.keys([ch('g')]);
    assert_eq!(h.selected(), "alpha");
    h.keys([key(KeyCode::End)]);
    assert_eq!(h.selected(), "zeta.txt");
    h.keys([key(KeyCode::Home)]);
    assert_eq!(h.selected(), "alpha");
    h.keys([key(KeyCode::Down), key(KeyCode::Backspace)]);
    assert_eq!(h.selected(), h.root.file_name().unwrap().to_str().unwrap(), "Backspace goes up");
}

#[test]
fn half_pages_move_by_half_the_view() {
    let names: Vec<String> = (0..100).map(|i| format!("f{i:03}")).collect();
    let mut h = harness(|r| tree(r, &names.iter().map(String::as_str).collect::<Vec<_>>()), "");
    h.screen_sized(120, 22); // 20 rows of list: half is 10.
    h.keys([ctrl('d')]);
    assert_eq!(h.selected(), "f010");
    h.keys([key(KeyCode::PageDown), key(KeyCode::PageDown)]);
    assert_eq!(h.selected(), "f030");
    h.keys([ctrl('u'), key(KeyCode::PageUp)]);
    assert_eq!(h.selected(), "f010");
    // The highlighted row stays on screen.
    h.keys([ch('G')]);
    assert!(h.screen_sized(120, 22).contains("f099"));
}

#[test]
fn going_up_highlights_the_folder_you_came_from() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('l')]);
    assert_eq!(h.at(), "gamma");
    h.keys([ch('h')]);
    assert_eq!(h.selected(), "gamma");
    // Opened directly on a path, and up twice: never the first row by accident.
    let mut h = harness(|r| tree(r, &["a/", "b/x/", "b/y/"]), "b/y");
    h.keys([ch('h')]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("b", "y"));
    h.keys([ch('h')]);
    assert_eq!(h.selected(), "b");
}

#[test]
fn l_on_a_file_does_nothing() {
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch('l')]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("", "zeta.txt"));
    assert!(h.host().is_empty());
}

#[test]
fn history_goes_back_and_forward() {
    let mut h = harness(sample, "");
    h.keys([ch('l'), ch('l')]); // alpha/inner
    assert_eq!(h.at(), "alpha/inner");
    h.keys([ch('H')]);
    assert_eq!(h.at(), "alpha");
    h.keys([ch('H')]);
    assert_eq!(h.at(), "");
    h.keys([ch('H')]);
    assert_eq!(h.at(), "", "nothing further back");
    h.keys([ch('L'), ch('L')]);
    assert_eq!(h.at(), "alpha/inner");
    // Going somewhere new drops the forward history.
    h.keys([ch('H'), ch('H'), ch('j'), ch('l'), ch('L')]);
    assert_eq!(h.at(), "beta");
}

#[test]
fn a_symlink_is_marked_and_l_follows_it_to_its_target() {
    let mut h = harness(
        |r| {
            sample(r);
            std::os::unix::fs::symlink(r.join("alpha/inner"), r.join("beta/shortcut")).unwrap();
            std::os::unix::fs::symlink(r.join("notes.md"), r.join("beta/note-link")).unwrap();
        },
        "beta",
    );
    let s = h.screen();
    assert!(s.contains("shortcut/ →") && s.contains("note-link →"), "{s}");
    // shortcut/ sorts with the folders, first.
    assert_eq!(h.selected(), "shortcut");
    h.keys([ch('l')]);
    assert_eq!(h.at(), "alpha/inner", "the target folder, not beta/shortcut");
    assert_eq!(h.selected(), "deep.txt");
    // A link to a file is a file: l does nothing.
    h.keys([ch('H'), ch('G'), ch('l')]);
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("beta", "note-link"));
}

#[test]
fn narrow_windows_drop_the_parent_then_the_preview() {
    let mut h = harness(sample, "alpha");
    let wide = h.screen_sized(100, 12);
    assert!(wide.contains("beta/") && wide.contains("deep.txt"), "parent and preview at 100:\n{wide}");
    let mid = h.screen_sized(99, 12);
    assert!(!mid.contains("beta/") && mid.contains("deep.txt"), "no parent below 100:\n{mid}");
    let mid = h.screen_sized(60, 12);
    assert!(mid.contains("deep.txt"), "preview at 60:\n{mid}");
    let narrow = h.screen_sized(59, 12);
    assert!(!narrow.contains("deep.txt") && narrow.contains("inner/"), "only the current column:\n{narrow}");
}

#[test]
fn a_folder_privacy_blocks_says_full_disk_access() {
    let mut h = harness(sample, "");
    // beta is private; look at it in the preview, then go in.
    h.fakes.private.lock().unwrap().insert(h.root.join("beta"));
    h.keys([ch('j')]);
    let s = h.screen();
    assert!(s.contains("Rex Server") && s.contains("Full Disk Access"), "{s}");
    assert!(!s.contains("Permission denied"), "{s}");
    h.keys([ch('l')]);
    assert!(h.screen().contains("Full Disk Access"), "and in the current column");
}

#[test]
fn an_ordinary_permission_denial_says_so() {
    use std::os::unix::fs::PermissionsExt;
    let mut h = harness(
        |r| {
            sample(r);
            std::fs::set_permissions(r.join("beta"), std::fs::Permissions::from_mode(0o000)).unwrap();
        },
        "",
    );
    h.keys([ch('j')]);
    let s = h.screen();
    std::fs::set_permissions(h.root.join("beta"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(s.contains("Permission denied"), "{s}");
    assert!(!s.contains("Full Disk Access"), "{s}");
}

/// The open folder vanishing on its own: `tests/refresh.rs`.
#[test]
fn history_leading_into_a_vanished_folder_lands_on_its_parent() {
    let mut h = harness(sample, "");
    h.keys([ch('l'), ch('h')]);
    std::fs::remove_dir_all(h.root.join("alpha")).unwrap();
    h.keys([ch('H')]);
    assert_eq!(h.at(), "");
}

#[test]
fn d_does_nothing() {
    let mut h = harness(sample, "");
    let before = h.screen();
    h.keys([ch('d')]);
    assert_eq!(h.screen(), before);
    assert!(h.host().is_empty());
    assert!(h.root.join("alpha").exists());
}

#[test]
fn a_slow_folder_shows_loading_and_keys_still_move() {
    let mut h = harness(sample, "");
    h.fakes.slow.lock().unwrap().insert(h.root.join("beta"), Duration::from_millis(600));
    h.keys_now([ch('j')]);
    assert!(h.screen().contains("loading"), "the preview says loading");
    // Keys answer at once while beta is still listing.
    let t = Instant::now();
    h.keys_now([ch('j'), ch('j'), ch('k')]);
    assert!(t.elapsed() < Duration::from_millis(100));
    assert_eq!(h.selected(), "gamma");
    // Going into a slow folder: its column says loading, and h still leaves it.
    let mut h = harness(sample, "");
    h.fakes.slow.lock().unwrap().insert(h.root.join("gamma"), Duration::from_millis(600));
    h.keys_now([ch('j'), ch('j'), ch('l')]);
    assert_eq!(h.at(), "gamma");
    assert!(h.screen().contains("loading"));
    h.keys_now([ch('h'), ch('j')]);
    assert_eq!(h.selected(), "notes.md");
    h.app.wait();
}

#[test]
fn ten_thousand_entries_list_in_under_200_ms() {
    let mut h = harness(
        |r| {
            std::fs::create_dir(r.join("big")).unwrap();
            for i in 0..10_000 {
                std::fs::write(r.join(format!("big/file{i}.txt")), b"").unwrap();
            }
        },
        "",
    );
    // Timed until the rows show: the watch's confirming listing (`App::now_watching`) follows in
    // the background.
    let t = Instant::now();
    h.keys_now([ch('l')]);
    h.until("the 10,000 rows", |h| h.app.entries(&h.app.cwd).len() == 10_000);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(200), "took {took:?}");
    h.app.wait();
    // Moving through it keeps up: a hundred key presses, drawn each time, within a second.
    let t = Instant::now();
    for _ in 0..100 {
        h.keys_now([ch('j')]);
        h.screen();
    }
    assert!(t.elapsed() < Duration::from_millis(1000), "100 moves took {:?}", t.elapsed());
}

#[test]
fn the_key_bar_shows_at_most_eight_live_keys() {
    let mut h = harness(sample, "");
    let has = |h: &Harness, k: &str| h.bar_keys().iter().any(|x| x == k);
    let keys = h.bar_keys();
    assert!(keys.len() <= 8 && keys.last().is_some_and(|k| k == "?"), "{keys:?}");
    assert!(has(&h, "l"), "on a folder, l goes in");
    assert!(!has(&h, "H") && !has(&h, "L"), "no history yet: {keys:?}");
    h.keys([ch('G')]);
    assert!(!has(&h, "l"), "on a file, l does nothing");
    h.keys([ch('g'), ch('l')]);
    assert!(has(&h, "H"));
    h.keys([ch('H')]);
    assert!(has(&h, "L"));
    assert!(h.screen().lines().last().unwrap().contains("? keys"));
}

/// Every key the bar shows, in every state that changes it, does what its word says: the bar's
/// keys are read from `ACTIONS`, so a rebind can't leave the bar stale.
#[test]
fn every_key_bar_hint_presses_its_action() {
    use files::actions::Action::{self, *};
    let does: &[(&str, Action)] = &[
        ("go in", Enter),
        ("more", Menu),
        ("paste", Paste),
        ("paste into", PasteInto),
        ("move here", Paste),
        ("copy", Copy),
        ("cut", Cut),
        ("jobs", Jobs),
        ("find", Find),
        ("clear", Cancel),
        ("clear filter", Cancel),
        ("trash", Trash),
        ("up", Parent),
        ("back", HistoryBack),
        ("forward", HistoryForward),
        ("open", OpenDefault),
        ("reveal", Reveal),
        ("info", Info),
        ("preview", Info),
        ("quit", Quit),
        ("keys", Help),
        ("pick", Menu),
        ("close", Cancel),
        ("cancel job", Menu),
        ("edit", Menu),
    ];
    let press = |k: &str| match k {
        "enter" => key(KeyCode::Enter),
        "esc" => key(KeyCode::Esc),
        _ => ch(k.chars().next().unwrap()),
    };
    let mut h = harness(sample, "");
    let mut seen = std::collections::HashSet::new();
    let mut check = |h: &Harness| {
        for (k, w) in h.app.hints() {
            let (k, w) = (k.to_string(), w.to_string());
            let a = does.iter().find(|(x, _)| *x == w).unwrap_or_else(|| panic!("{k} {w}: unknown word")).1;
            assert_eq!(files::actions::lookup(press(&k)), Some(a), "the bar's {k} {w}");
            seen.insert(w);
        }
    };
    check(&h);
    // History both ways, a selection, then a clipboard on a folder, a filter, and overlays.
    h.keys([ch('l'), ch('h'), ch('H'), ch('H')]);
    check(&h);
    h.keys([ch(' ')]);
    check(&h);
    h.keys([ch('c'), ch('g')]);
    check(&h);
    h.keys([ch('i')]);
    check(&h);
    h.keys([ch('/'), ch('a'), key(KeyCode::Enter)]);
    check(&h);
    for open in [key(KeyCode::Enter), ch('?'), ch('T'), ch(',')] {
        h.keys([open]);
        check(&h);
        h.keys([key(KeyCode::Esc)]);
    }
    // A selection on a file, before history fills the bar.
    let mut h = harness(sample, "");
    h.keys([ch('G'), ch(' ')]);
    check(&h);
    for w in ["trash", "move here", "paste into", "forward", "clear filter", "pick", "edit", "cancel job"] {
        assert!(seen.contains(w), "{w} never showed: {seen:?}");
    }
}

#[test]
fn b_hides_the_key_bar_and_it_stays_hidden_after_a_restart() {
    let mut h = harness(sample, "");
    h.keys([ch('b')]);
    assert!(!h.screen().contains("? keys"));
    let mut h = h.restart("");
    assert!(!h.screen().contains("? keys"), "still hidden");
    h.keys([ch('b')]);
    assert!(h.screen().contains("? keys"));
}

#[test]
fn question_mark_toggles_help() {
    let mut h = harness(sample, "");
    h.keys([ch('?')]);
    let s = h.screen();
    assert!(s.contains("Reveal in Finder") && s.contains("Back to the previous folder"), "{s}");
    h.keys([ch('?')]);
    assert!(!h.screen().contains("Back to the previous folder"));
    h.keys([ch('?'), key(KeyCode::Esc)]);
    assert!(!h.screen().contains("Back to the previous folder"));
}

#[test]
fn the_enter_menu_shows_keys_and_they_work_inside_it() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j'), ch('j')]); // notes.md
    h.keys([key(KeyCode::Enter)]);
    let s = h.screen();
    let row =
        |label: &str| s.lines().find(|l| l.contains(label)).unwrap_or_else(|| panic!("{label}:\n{s}")).to_string();
    assert!(row("Open ").trim_end().trim_end_matches('│').trim_end().ends_with(" o"), "{s}");
    assert!(row("Reveal in Finder").contains(" O"), "{s}");
    assert!(s.contains("Open with…") && s.contains("Quick Look"), "{s}");
    assert!(!s.contains("Go in"), "a file has no way in");
    // O inside the menu reveals the item and closes the menu.
    h.keys([ch('O')]);
    assert_eq!(h.host(), vec![format!("reveal:{}", h.path("notes.md"))]);
    assert!(!h.screen().contains("Quick Look"));
    // By row: down to Quick Look, Enter.
    h.keys([key(KeyCode::Enter), ch('G'), key(KeyCode::Enter)]);
    assert_eq!(h.host().last().unwrap(), &format!("quick_look:{}", h.path("notes.md")));
    h.keys([key(KeyCode::Enter), ch('j'), ch('j'), key(KeyCode::Enter)]);
    assert_eq!(h.host().last().unwrap(), &format!("open_with:{}", h.path("notes.md")));
    // Esc closes it without doing anything.
    let n = h.host().len();
    h.keys([key(KeyCode::Enter), key(KeyCode::Esc)]);
    assert_eq!(h.host().len(), n);
    assert!(!h.screen().contains("Quick Look"));
}

#[test]
fn o_and_o_shift_work_as_keys() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('o'), ch('O')]);
    assert_eq!(h.host(), vec![format!("open:{}", h.path("beta")), format!("reveal:{}", h.path("beta"))]);
}

#[test]
fn a_folders_menu_goes_in_with_l() {
    let mut h = harness(sample, "");
    h.keys([key(KeyCode::Enter)]);
    assert!(h.screen().contains("Go in"));
    h.keys([ch('l')]);
    assert_eq!(h.at(), "alpha");
}

#[test]
fn enter_on_an_empty_folder_opens_the_menu_for_the_folder() {
    let mut h = harness(sample, "gamma");
    assert!(h.screen().contains("empty"));
    h.keys([key(KeyCode::Enter)]);
    let s = h.screen();
    assert!(s.contains(" gamma ") && s.contains("Reveal in Finder"), "{s}");
    h.keys([ch('o')]);
    assert_eq!(h.host(), vec![format!("open:{}", h.path("gamma"))]);
}

#[test]
fn q_ctrl_q_and_ctrl_c_quit() {
    for k in [ch('q'), ctrl('q'), ctrl('c')] {
        let mut h = harness(sample, "");
        h.keys([k]);
        assert!(h.app.quit);
    }
}

#[test]
fn opening_on_a_file_highlights_it_in_its_folder() {
    let h = harness(sample, "alpha/two.txt");
    assert_eq!((h.at().as_str(), h.selected().as_str()), ("alpha", "two.txt"));
    let h = harness(sample, "alpha/missing/deeper");
    assert_eq!(h.at(), "alpha");
}

#[test]
fn the_terminal_cursor_sits_on_the_highlighted_row() {
    let mut h = harness(sample, "");
    h.keys([ch('j'), ch('j')]);
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 24)).unwrap();
    t.draw(|f| files::ui::draw(f, &mut h.app)).unwrap();
    let p = t.get_cursor_position().unwrap();
    assert_eq!(p.y, 2);
    assert_eq!(p.x, 24, "the current column starts a fifth of the way across");
}

/// No test lists the shared temp folder (`$TMPDIR` held 150,000 entries when every job test hit
/// its 10 s wait at once: each harness was listing and sorting it). The scratch folder's parent
/// column is the first thing every test lists, and a test that goes up from the scratch root lists
/// that folder's parent too: both are private, holding only the way down.
#[test]
fn the_scratch_folders_parent_and_grandparent_hold_only_it() {
    let h = harness(sample, "");
    for up in h.root.ancestors().skip(1).take(2) {
        assert_eq!(std::fs::read_dir(up).unwrap().count(), 1, "{}", up.display());
    }
}

/// The list overlays share their keys: j/k/g/G move within the list (clamped), Esc closes, q quits.
#[test]
fn list_overlays_move_close_and_quit_alike() {
    use files::app::Overlay;
    let at = |h: &Harness| match &h.app.overlay {
        Some(Overlay::Menu(m)) => Some((m.sel, m.rows.len() - 1)),
        Some(Overlay::Settings(v)) => Some((v.sel, files::settings::FAVORITES - 1)),
        Some(Overlay::Help { scroll }) => Some((*scroll, files::actions::help_lines().len() - 1)),
        Some(Overlay::Jobs { sel }) => Some((*sel, 0)),
        _ => None,
    };
    for open in [key(KeyCode::Enter), ch(','), ch('?'), ch('T')] {
        let mut h = harness(sample, "");
        h.keys([open]);
        let (_, last) = at(&h).expect("open");
        h.keys([ch('k')]);
        assert_eq!(at(&h), Some((0, last)), "k stops at the top");
        h.keys([ch('j')]);
        assert_eq!(at(&h), Some((1.min(last), last)));
        h.keys([ch('G')]);
        assert_eq!(at(&h), Some((last, last)), "G to the bottom");
        h.keys([ch('j')]);
        assert_eq!(at(&h), Some((last, last)), "j stops at the bottom");
        h.keys([ch('g')]);
        assert_eq!(at(&h), Some((0, last)), "g to the top");
        h.keys([key(KeyCode::Esc)]);
        assert!(h.app.overlay.is_none() && !h.app.quit, "Esc closes");
        h.keys([open, ch('q')]);
        assert!(h.app.quit, "q quits");
    }
}
