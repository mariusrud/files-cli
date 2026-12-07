//! The real `Fs` on a temp folder on the home volume: copy and move (through the jobs, as a paste
//! runs them), rename and trash. Touches nothing outside its own temp folder, and takes what it
//! trashed back out of the Trash.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use files::fs::{Fs, LocalFs};
use files::jobs::{Event, Job, Jobs, skip_all};

/// Runs one job to its end on the real disk; its message.
fn run(root: &Path, job: Job) -> String {
    let (tx, events) = channel::<Event>();
    let report = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    let mut jobs = Jobs::new(Arc::new(LocalFs), root.join("journal"), skip_all(), report);
    jobs.start(job);
    let mut said = vec![];
    while !jobs.idle() {
        let e = events.recv_timeout(Duration::from_secs(30)).expect("the job finishes");
        said.extend(jobs.accept(e).and_then(|o| o.message));
    }
    said.join(" | ")
}

/// Removes what the test trashed from the Trash, whatever happens to the test.
struct Untrash(Vec<PathBuf>);

impl Drop for Untrash {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[test]
fn the_real_fs_copies_moves_renames_and_trashes() {
    let dir = tempfile::Builder::new().prefix("files-smoke").tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    assert_eq!(LocalFs.volume(&root).unwrap(), LocalFs.volume(&home).unwrap(), "on the home volume");
    let (a, b) = (root.join("a"), root.join("b"));
    std::fs::create_dir(&a).unwrap();
    LocalFs.create_dir(&b).unwrap();
    std::fs::write(a.join("note.txt"), "hello").unwrap();

    let said = run(&root, Job::Copy { items: vec![a.join("note.txt")], dest: b.clone() });
    assert!(said.contains("Copied 1 item"), "{said}");
    assert_eq!(std::fs::read_to_string(b.join("note.txt")).unwrap(), "hello");

    LocalFs.rename(&b.join("note.txt"), &b.join("renamed.txt")).unwrap();
    let taken = LocalFs.rename(&a.join("note.txt"), &b.join("renamed.txt")).unwrap_err();
    assert_eq!(taken.kind(), std::io::ErrorKind::AlreadyExists, "a rename never replaces");

    let said = run(&root, Job::Move { items: vec![a.join("note.txt")], dest: root.clone() });
    assert!(said.contains("Moved 1 item"), "{said}");
    assert!(root.join("note.txt").exists() && !a.join("note.txt").exists());

    LocalFs.create_file(&root.join("gone.txt")).unwrap();
    let went = LocalFs::trash_one(&root.join("gone.txt")).unwrap();
    let _untrash = Untrash(vec![went.clone()]);
    assert!(!root.join("gone.txt").exists(), "out of its folder");
    assert!(went.starts_with(home.join(".Trash")), "into the Trash: {}", went.display());
    std::fs::remove_file(&went).expect("taken back out of the Trash");
}
