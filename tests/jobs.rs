//! Copies and moves as background jobs: progress, cancel, temp names and the start-up sweep,
//! moves across volumes, and cloud placeholders.

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::*;
use tui_story::ratatui::crossterm::event::KeyCode;

/// A scratch tree with an 8 MiB `big.bin` (eight chunks of a copy) and an empty `dest`.
fn big(r: &std::path::Path) {
    tree(r, &["dest/"]);
    std::fs::write(r.join("big.bin"), vec![7u8; 8 << 20]).unwrap();
}

fn status(h: &mut Harness) -> String {
    h.screen_sized(300, 24).lines().rev().nth(1).unwrap().to_string()
}

#[test]
fn a_copy_shows_progress_and_keys_still_answer() {
    let mut h = harness(big, "");
    *h.fakes.chunk_delay.lock().unwrap() = Duration::from_millis(40);
    // big.bin sorts after dest/: copy it, paste into dest.
    h.keys([ch('j'), ch('c'), ch('k'), ch('V')]);
    let t = Instant::now();
    h.keys_now([ch('j'), ch('k')]);
    assert!(t.elapsed() < Duration::from_millis(50), "the paste returned at once");
    h.until("progress", |h| status(h).contains("big.bin") && status(h).contains('%'));
    assert!(status(&mut h).contains("Copy big.bin to dest"), "{}", status(&mut h));
    // T lists it.
    h.keys([ch('T')]);
    assert!(h.screen().contains("Copy big.bin to dest"), "{}", h.screen());
    h.keys([key(KeyCode::Esc)]).settle();
    assert_eq!(std::fs::metadata(h.root.join("dest/big.bin")).unwrap().len(), 8 << 20);
    assert_eq!(h.names("dest"), ["big.bin"], "no temp name left");
}

#[test]
fn a_cancelled_copy_leaves_nothing_under_the_real_name() {
    let mut h = harness(big, "");
    *h.fakes.chunk_delay.lock().unwrap() = Duration::from_millis(40);
    h.keys([ch('j'), ch('c'), ch('k'), ch('V')]);
    h.until("progress", |h| status(h).contains('%'));
    // Midway, a temp name holds the partial copy; the real name doesn't exist yet.
    assert_eq!(h.names("dest").len(), 1);
    assert!(!h.root.join("dest/big.bin").exists());
    h.keys([ch('T'), key(KeyCode::Enter)]).settle();
    assert!(status(&mut h).contains("Cancelled"), "{}", status(&mut h));
    assert!(h.names("dest").is_empty(), "nothing at all: {:?}", h.names("dest"));
    assert!(h.root.join("big.bin").exists(), "the source is untouched");
}

#[test]
fn a_copy_that_dies_midway_leaves_a_temp_name_the_next_start_sweeps() {
    let mut h = harness(big, "");
    // The copy wedges after its first chunk and never hears the cancel: as good as a crash.
    h.fakes.stall.store(true, Ordering::SeqCst);
    h.keys([ch('j'), ch('c'), ch('k'), ch('V')]);
    h.until("a temp file", |h| !h.names("dest").is_empty());
    h.keys([ch('T'), key(KeyCode::Enter), key(KeyCode::Esc)]);
    let temp = h.names("dest");
    assert_eq!(temp.len(), 1);
    assert!(temp[0].starts_with('.'), "the temp name is hidden: {temp:?}");
    assert!(!h.root.join("dest/big.bin").exists(), "nothing under the real name");
    let h = h.restart("");
    assert!(h.names("dest").is_empty(), "swept on start: {:?}", h.names("dest"));
    // Let the wedged worker go; it finds its temp gone and gives up.
    h.fakes.stall.store(false, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(100));
    assert!(h.names("dest").is_empty());
}

#[test]
fn a_move_across_volumes_copies_then_trashes_the_source_once_the_copy_is_done() {
    let mut h = harness(big, "");
    h.fakes.volumes.lock().unwrap().push(h.root.join("dest"));
    *h.fakes.chunk_delay.lock().unwrap() = Duration::from_millis(40);
    h.keys([ch('j'), ch('x'), ch('k'), ch('V')]);
    h.until("progress", |h| status(h).contains('%'));
    assert!(h.root.join("big.bin").exists(), "the source stays while the copy runs");
    assert!(h.host().is_empty(), "nothing trashed yet");
    h.settle();
    assert_eq!(std::fs::metadata(h.root.join("dest/big.bin")).unwrap().len(), 8 << 20);
    assert_eq!(h.host(), vec![format!("trash:{}", h.path("big.bin"))]);
    assert!(!h.root.join("big.bin").exists());
}

#[test]
fn a_replace_trashes_the_old_item_only_once_the_new_one_is_complete() {
    let mut h = harness(big, "");
    std::fs::write(h.root.join("dest/big.bin"), "old").unwrap();
    *h.fakes.chunk_delay.lock().unwrap() = Duration::from_millis(40);
    h.keys([ch('j'), ch('c'), ch('k'), ch('V')]);
    h.until("the dialog", |h| h.screen().contains("big.bin is already in"));
    h.keys([key(KeyCode::Right), key(KeyCode::Enter)]); // Replace
    h.until("progress", |h| status(h).contains('%'));
    assert_eq!(std::fs::read_to_string(h.root.join("dest/big.bin")).unwrap(), "old", "kept while copying");
    assert!(h.host().is_empty(), "nothing trashed yet");
    h.settle();
    assert_eq!(h.host(), vec![format!("trash:{}", h.path("dest/big.bin"))]);
    assert_eq!(std::fs::metadata(h.root.join("dest/big.bin")).unwrap().len(), 8 << 20);
    // Cancelled midway, the old item stays.
    std::fs::write(h.root.join("dest/big.bin"), "old").unwrap();
    h.fakes.host.lock().unwrap().clear();
    h.keys([ch('V')]);
    h.until("the dialog", |h| h.screen().contains("big.bin is already in"));
    h.keys([key(KeyCode::Right), key(KeyCode::Enter)]);
    h.until("progress", |h| status(h).contains('%'));
    h.keys([ch('T'), key(KeyCode::Enter)]).settle();
    assert_eq!(std::fs::read_to_string(h.root.join("dest/big.bin")).unwrap(), "old", "the old item stays");
    assert!(h.host().is_empty(), "nothing trashed");
}

#[test]
fn a_cancelled_move_across_volumes_keeps_the_source() {
    let mut h = harness(big, "");
    h.fakes.volumes.lock().unwrap().push(h.root.join("dest"));
    *h.fakes.chunk_delay.lock().unwrap() = Duration::from_millis(40);
    h.keys([ch('j'), ch('x'), ch('k'), ch('V')]);
    h.until("progress", |h| status(h).contains('%'));
    h.keys([ch('T'), key(KeyCode::Enter)]).settle();
    assert!(h.root.join("big.bin").exists());
    assert!(h.host().is_empty(), "nothing trashed");
    assert!(h.names("dest").is_empty());
}

#[test]
fn copying_a_placeholder_downloads_it_and_a_move_on_one_volume_does_not() {
    let mut h = harness(|r| tree(r, &["cloud/a.txt", "cloud/b.txt", "here/"]), "cloud");
    for n in ["a.txt", "b.txt"] {
        h.fakes.dataless.lock().unwrap().insert(h.root.join("cloud").join(n));
    }
    h.keys([ch('j'), ch('x'), ch('h'), ch('j'), ch('V')]); // b.txt cut, into here
    h.settle();
    assert!(h.host().is_empty(), "a move within one volume reads nothing: {:?}", h.host());
    assert_eq!(h.names("here"), ["b.txt"]);
    h.keys([ch('k'), ch('l'), ch('c'), ch('h'), ch('j'), ch('V')]); // a.txt copied, into here
    h.settle();
    assert_eq!(h.names("here"), ["a.txt", "b.txt"]);
    assert_eq!(h.host(), vec![format!("download:{}", h.path("cloud/a.txt"))]);
}

#[test]
fn remove_temp_refuses_anything_but_a_temp_name() {
    use files::fs::{Fs, LocalFs};
    let dir = tempfile::tempdir().unwrap();
    let keep = dir.path().join("keep");
    tree(dir.path(), &["keep/a.txt", "notes.md"]);
    assert!(LocalFs.remove_temp(&keep).is_err(), "a user's folder is not a temp item");
    assert!(LocalFs.remove_temp(&dir.path().join("notes.md")).is_err());
    assert!(keep.join("a.txt").exists() && dir.path().join("notes.md").exists(), "both untouched");
}

#[test]
fn a_name_taken_midway_through_a_copy_goes_to_the_conflict_seam() {
    use files::jobs::{Answer, Event, Job, Jobs, Resolution};
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    big(&root);
    let fakes = Arc::new(Fakes::default());
    fakes.stall.store(true, Ordering::SeqCst);
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let ask = Arc::new(move |item: &std::path::Path, taken: &std::path::Path| {
        log.lock().unwrap().push((item.to_path_buf(), taken.to_path_buf()));
        Answer::once(Resolution::Skip)
    });
    let (tx, events) = std::sync::mpsc::channel::<Event>();
    let report = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    let mut jobs = Jobs::new(Arc::new(FakeFs(fakes.clone())), root.join("journal"), ask, report);
    jobs.start(Job::Copy { items: vec![root.join("big.bin")], dest: root.join("dest") });
    let t = Instant::now();
    while std::fs::read_dir(root.join("dest")).unwrap().count() == 0 {
        assert!(t.elapsed() < Duration::from_secs(10), "no temp file");
        std::thread::sleep(Duration::from_millis(5));
    }
    // Someone else takes the name while the copy runs.
    std::fs::write(root.join("dest/big.bin"), "theirs").unwrap();
    fakes.stall.store(false, Ordering::SeqCst);
    let mut out = vec![];
    while !jobs.idle() {
        out.extend(jobs.accept(events.recv_timeout(Duration::from_secs(10)).expect("the job finishes")));
    }
    assert_eq!(*asked.lock().unwrap(), [(root.join("big.bin"), root.join("dest/big.bin"))]);
    assert_eq!(std::fs::read_to_string(root.join("dest/big.bin")).unwrap(), "theirs", "not replaced");
    assert_eq!(std::fs::read_dir(root.join("dest")).unwrap().count(), 1, "no temp left");
    let msg = out.iter().filter_map(|o| o.message.clone()).collect::<Vec<_>>().join(" | ");
    assert!(msg.contains("skipped big.bin"), "{msg}");
}

#[test]
fn a_placeholder_that_does_not_download_fails_the_copy_clearly_and_is_never_read() {
    let mut h = harness_with(
        |r| tree(r, &["cloud/a.txt", "here/"]),
        "cloud",
        |f| *f.download_fails.lock().unwrap() = Some("still downloading after 120 s".into()),
    );
    h.fakes.dataless.lock().unwrap().insert(h.root.join("cloud/a.txt"));
    h.fakes.reads.lock().unwrap().clear(); // the preview's look, before it was marked
    h.keys([ch('c'), ch('h'), ch('j'), ch('V')]).settle();
    assert_eq!(h.host(), vec![format!("download:{}", h.path("cloud/a.txt"))]);
    assert!(
        !h.fakes.reads.lock().unwrap().contains(&h.root.join("cloud/a.txt")),
        "not read while online only: {:?}",
        h.fakes.reads.lock().unwrap()
    );
    assert!(h.names("here").is_empty(), "nothing left: {:?}", h.names("here"));
    assert!(status(&mut h).contains("failed: a.txt: still downloading after 120 s"), "{}", status(&mut h));
}
