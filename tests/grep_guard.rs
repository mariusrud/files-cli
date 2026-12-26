//! Content search runs ripgrep only under the I/O guard (ADR `2026-12-07_cloud-placeholders-never-read`).
//! Its own test binary: the guard is process-wide and can't be unset.

use std::sync::atomic::AtomicBool;

use files::fs::{Fs, LocalFs};

unsafe extern "C" {
    fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
}

#[test]
fn content_search_refuses_without_the_io_guard_and_finds_lines_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.txt"), "x\nfind: me here\n").unwrap();
    let stop = AtomicBool::new(false);
    // A process inherits the policy, and agent shells hand theirs down already guarded.
    // IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, IOPOL_MATERIALIZE_DATALESS_FILES_ON: see `man setiopolicy_np`.
    assert_eq!(unsafe { setiopolicy_np(3, 0, 2) }, 0);
    let refused = LocalFs.grep(&root, "me here", &stop).unwrap_err();
    assert!(format!("{refused:#}").contains("I/O guard"), "{refused:#}");

    files::fs::guard_io().unwrap();
    let hits = LocalFs.grep(&root, "me here", &stop).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].path.clone(), hits[0].line, hits[0].text.as_str()), (root.join("a.txt"), 2, "find: me here"));
}
