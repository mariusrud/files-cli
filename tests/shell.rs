//! The `fs` zsh function (`shell/fs.zsh`), run in a real zsh against a stand-in `files` that
//! "visits" a folder and quits.

use std::path::Path;
use std::process::Command;

/// A stand-in `files`: writes `dest` to the file after `--cwd-file`, if it was given one.
fn stub(bin: &Path, dest: &Path) {
    let script = format!(
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = --cwd-file ]; then printf '%s' '{}' > \"$2\"; fi\n  shift\ndone\n",
        dest.display()
    );
    let f = bin.join("files");
    std::fs::write(&f, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn zsh(bin: &Path, start: &Path, line: &str) -> String {
    let wrapper = Path::new(env!("CARGO_MANIFEST_DIR")).join("shell/fs.zsh");
    let out = Command::new("zsh")
        .arg("-f")
        .arg("-c")
        .arg(format!("source '{}'; cd '{}'; {line}; pwd", wrapper.display(), start.display()))
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn fs_lands_the_shell_in_the_last_folder_and_bare_files_does_not() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().canonicalize().unwrap();
    let (bin, start, dest) = (root.join("bin"), root.join("start"), root.join("dest"));
    for d in [&bin, &start, &dest] {
        std::fs::create_dir(d).unwrap();
    }
    stub(&bin, &dest);
    assert_eq!(zsh(&bin, &start, "fs"), dest.display().to_string());
    assert_eq!(zsh(&bin, &start, "files"), start.display().to_string());
    // The temp file it reads is cleaned up, and a missing folder leaves the shell where it was.
    std::fs::remove_dir(&dest).unwrap();
    assert_eq!(zsh(&bin, &start, "fs"), start.display().to_string());
}
