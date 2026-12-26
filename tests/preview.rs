//! The preview column and info, driven by keys on a scratch folder: text and code coloured,
//! binaries described, info toggled with `i`, and cloud placeholders never read.

mod common;

use common::*;
use tui_story::ratatui::crossterm::event::KeyCode;

fn code(root: &std::path::Path) {
    std::fs::write(root.join("main.rs"), "fn main() {\n    let answer = 42;\n}\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::write(root.join("app.ts"), "export const answer: number = 42;\n").unwrap();
}

/// A colour the 16-colour palette names, not the terminal's default.
fn ansi(c: Option<Color>) -> bool {
    !matches!(c, None | Some(Color::Reset | Color::Rgb(..) | Color::Indexed(_)))
}

#[test]
fn code_previews_syntax_coloured_in_ansi_colours() {
    let mut h = harness(code, "main.rs");
    let s = h.screen();
    assert!(s.contains("fn main() {") && s.contains("let answer = 42;"), "{s}");
    assert!(ansi(h.fg_of("fn main")), "Rust keyword coloured: {:?}", h.fg_of("fn main"));
}

#[test]
fn toml_and_typescript_have_grammars() {
    let mut h = harness(code, "Cargo.toml");
    assert!(h.screen().contains("[package]"));
    assert!(ansi(h.fg_of("package]")), "TOML table coloured");
    let mut h = harness(code, "app.ts");
    assert!(h.screen().contains("export const answer"));
    assert!(ansi(h.fg_of("export")), "TypeScript keyword coloured");
}

#[test]
fn plain_text_is_not_coloured() {
    let mut h = harness(|r| std::fs::write(r.join("plain.txt"), "just words\n").unwrap(), "plain.txt");
    assert!(h.screen().contains("just words"));
    assert!(!ansi(h.fg_of("just words")));
}

#[test]
fn the_preview_stops_at_a_thousand_lines() {
    let text: String = (1..=1500).map(|i| format!("line {i:04}\n")).collect();
    let mut h = harness(|r| std::fs::write(r.join("long.txt"), &text).unwrap(), "long.txt");
    let s = h.screen_sized(120, 1600);
    assert!(s.contains("line 0001") && s.contains("line 1000"), "first thousand shown");
    assert!(!s.contains("line 1001"), "and no more");
}

#[test]
fn a_binary_shows_its_kind_and_size_not_its_bytes() {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(std::iter::repeat_n(b'A', 52_000));
    let mut h = harness(|r| std::fs::write(r.join("logo.png"), &bytes).unwrap(), "logo.png");
    let s = h.screen();
    assert!(s.contains("PNG image") && s.contains("52 KB"), "{s}");
    assert!(!s.contains("IHDR") && !s.contains("AAAA"), "{s}");
}

#[test]
fn i_shows_info_and_i_again_goes_back_to_the_preview() {
    let mut h = harness(code, "Cargo.toml");
    h.keys([ch('i')]);
    let s = h.screen();
    assert!(s.contains("Kind") && s.contains("TOML"), "Finder's kind: {s}");
    assert!(s.contains("Size") && s.contains("24 bytes"), "{s}");
    assert!(s.contains("Where") && s.contains(h.root.file_name().unwrap().to_str().unwrap()), "{s}");
    assert!(s.contains("Created") && s.contains("Modified"), "{s}");
    assert!(!s.contains("[package]"), "info replaces the preview: {s}");
    // Info follows the cursor.
    h.keys([ch('G')]);
    assert!(h.screen().contains("35 bytes"), "main.rs's size: {}", h.screen());
    h.keys([ch('i')]);
    assert!(h.screen().contains("let answer"), "back to the preview");
    assert!(!h.screen().contains("Modified"));
}

#[test]
fn a_folders_size_is_computed_in_the_background_and_arrives_later() {
    let mut h = harness(|r| tree(r, &["big/sub/"]), "");
    std::fs::write(h.root.join("big/a.bin"), vec![1u8; 3000]).unwrap();
    std::fs::write(h.root.join("big/sub/b.bin"), vec![1u8; 2000]).unwrap();
    h.fakes.slow_size.lock().unwrap().insert(h.root.join("big"), std::time::Duration::from_millis(500));
    h.keys_now([ch('i')]);
    // The folder's info lands first; its size is still being worked out, and keys still work.
    let t = std::time::Instant::now();
    while !h.screen().contains("Folder") {
        assert!(t.elapsed().as_secs() < 5, "info never came");
        h.app.poll();
    }
    assert!(h.screen().contains("calculating…"), "{}", h.screen());
    h.app.wait();
    assert!(h.screen().contains("5.0 KB (5,000 bytes)"), "{}", h.screen());
}

#[test]
fn info_shows_a_symlinks_target() {
    let mut h = harness(
        |r| {
            sample(r);
            std::os::unix::fs::symlink(r.join("notes.md"), r.join("beta/note-link")).unwrap();
        },
        "beta/note-link",
    );
    h.keys([ch('i')]);
    let s = h.screen_sized(400, 24);
    let line = s.lines().find(|l| l.contains("Link to")).unwrap_or_else(|| panic!("{s}"));
    assert!(line.contains(&h.path("notes.md")), "{line}");
}

/// Ticket 04's guard: a placeholder is shown, previewed and inspected without one read.
#[test]
fn a_cloud_placeholder_is_never_read() {
    let h = harness(
        |r| {
            tree(r, &["Drive/a.txt", "Drive/logo.png"]);
            std::fs::write(r.join("Drive/b.rs"), "fn secret() {}\n").unwrap();
        },
        "",
    );
    // Mark every file dataless, then start afresh in the folder, counting reads from there.
    for n in ["a.txt", "logo.png", "b.rs"] {
        h.fakes.dataless.lock().unwrap().insert(h.root.join("Drive").join(n));
    }
    h.fakes.reads.lock().unwrap().clear();
    let mut h = h.restart("Drive");
    let s = h.screen();
    assert!(s.contains("a.txt ☁") && s.contains("b.rs ☁") && s.contains("logo.png ☁"), "{s}");
    // Browse through them, previewing, then with info, then open the menu on each.
    h.keys([ch('g'), ch('j'), ch('j'), ch('i'), ch('k'), ch('k')]);
    for _ in 0..3 {
        h.keys([key(KeyCode::Enter), key(KeyCode::Esc), ch('j')]);
    }
    h.keys([ch('i'), ch('g')]);
    let s = h.screen();
    assert!(s.contains("Online only"), "{s}");
    assert!(!s.contains("fn secret"), "{s}");
    assert_eq!(*h.fakes.reads.lock().unwrap(), Vec::<std::path::PathBuf>::new(), "no placeholder was read");
    // The check can fail: a file that is here is read for its preview.
    h.fakes.dataless.lock().unwrap().clear();
    let mut h = h.restart("Drive/b.rs");
    assert!(h.screen().contains("fn secret"));
    // Once more when the watch is live, which it may be only after this.
    let reads = h.fakes.reads.lock().unwrap();
    assert!(!reads.is_empty() && reads.iter().all(|read| *read == h.root.join("Drive/b.rs")), "{reads:?}");
}

/// Story 21 for folders: an online-only folder is neither listed for the preview nor entered.
#[test]
fn a_cloud_only_folder_is_never_listed() {
    let h = harness(|r| tree(r, &["Drive/Photos/a.jpg", "Drive/doc.txt"]), "");
    h.fakes.dataless.lock().unwrap().insert(h.root.join("Drive/Photos"));
    h.fakes.reads.lock().unwrap().clear();
    // Start on the file beside it, then move onto the folder.
    let mut h = h.restart("Drive/doc.txt");
    h.keys([ch('g')]);
    assert_eq!(h.selected(), "Photos");
    let s = h.screen();
    assert!(s.contains("Online only") && !s.contains("a.jpg"), "the preview says so: {s}");
    h.keys([ch('l')]);
    assert_eq!(h.at(), "Drive", "l stays put");
    // Wide enough for the status line's message after the scratch path.
    let s = h.screen_sized(200, 24);
    assert!(s.contains("Photos is online only"), "l explains: {s}");
    let photos = h.root.join("Drive/Photos");
    assert!(!h.fakes.reads.lock().unwrap().contains(&photos), "the folder was never listed");
}

/// Story 13 for the backstop: a listing that still meets the I/O guard (`EDEADLK`) says the folder
/// is online only, not the system's words.
#[test]
fn a_listing_the_guard_stops_says_online_only() {
    let h = harness(|r| tree(r, &["Drive/Photos/a.jpg"]), "");
    h.fakes.dataless.lock().unwrap().insert(h.root.join("Drive/Photos"));
    let mut h = h.restart("Drive/Photos");
    let s = h.screen();
    assert!(s.contains("online only") && !s.contains("os error"), "{s}");
}

#[test]
fn the_menu_downloads_a_placeholder_and_removes_a_download() {
    let h = harness(|r| tree(r, &["Drive/doc.txt", "Drive/here.txt", "local.txt"]), "");
    h.fakes.dataless.lock().unwrap().insert(h.root.join("Drive/doc.txt"));
    let mut h = h.restart("Drive/doc.txt");
    h.keys([key(KeyCode::Enter)]);
    let s = h.screen();
    assert!(s.contains("Download") && !s.contains("Remove download"), "{s}");
    h.keys([ch('G'), key(KeyCode::Enter)]);
    assert_eq!(h.host(), vec![format!("download:{}", h.path("Drive/doc.txt"))]);
    let s = h.screen_sized(200, 24);
    assert!(s.contains("Downloaded doc.txt") && s.contains("doc.txt ") && !s.contains("doc.txt ☁"), "{s}");
    // Now it is a downloaded cloud file: the menu offers to remove the download instead.
    h.keys([key(KeyCode::Enter)]);
    let s = h.screen();
    assert!(s.contains("Remove download") && !s.contains(" Download "), "{s}");
    h.keys([ch('G'), key(KeyCode::Enter)]);
    assert_eq!(h.host().last().unwrap(), &format!("evict:{}", h.path("Drive/doc.txt")));
    assert!(h.screen().contains("doc.txt ☁"), "{}", h.screen());
    // A local file has neither row.
    h.keys([ch('h'), ch('G'), key(KeyCode::Enter)]);
    let s = h.screen();
    assert!(!s.contains("Download") && !s.contains("download"), "{s}");
}

#[test]
fn the_key_bar_offers_i_where_there_is_an_item() {
    let mut h = harness(|r| tree(r, &["empty/", "a.txt"]), "a.txt");
    let bar = |h: &Harness| h.app.hints().iter().map(|x| format!("{} {}", x.key, x.what)).collect::<Vec<_>>();
    assert!(bar(&h).contains(&"i info".to_string()), "{:?}", bar(&h));
    h.keys([ch('i')]);
    assert!(bar(&h).contains(&"i preview".to_string()), "{:?}", bar(&h));
    h.keys([ch('i'), ch('g'), ch('l')]);
    assert!(!bar(&h).iter().any(|k| k.starts_with("i ")), "nothing to inspect: {:?}", bar(&h));
}
