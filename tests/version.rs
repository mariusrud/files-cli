use std::process::Command;

fn says(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn version_names_the_commit_it_was_built_from() {
    let commit = says("git", &["rev-parse", "--short=12", "HEAD"]);
    let version = says(env!("CARGO_BIN_EXE_files"), &["--version"]);
    assert_eq!(version, format!("files {} ({commit})", env!("CARGO_PKG_VERSION")));
}
