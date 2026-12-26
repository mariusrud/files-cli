use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Parser;

use files::app::App;
use files::fs::LocalFs;
use files::settings::Settings;
use files::state::State;

/// A Finder for the terminal.
#[derive(Parser)]
#[command(version = concat!(env!("CARGO_PKG_VERSION"), env!("FILES_COMMIT")))]
struct Cli {
    /// Where to open (default: the current directory).
    path: Option<PathBuf>,
    /// On quit, write the last folder visited here (the `fs` shell function reads it).
    #[arg(long, value_name = "FILE")]
    cwd_file: Option<PathBuf>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // Before anything touches the disk: a cloud placeholder's read fails instead of downloading.
    files::fs::guard_io().context("couldn't set the I/O policy that keeps cloud files online only")?;
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        bail!("files needs a terminal");
    }
    let here = std::env::current_dir()?;
    // The shell's own spelling of where it is, so a symlinked folder keeps its name.
    let here = std::env::var_os("PWD")
        .map(PathBuf::from)
        .filter(|p| std::fs::canonicalize(p).ok() == std::fs::canonicalize(&here).ok())
        .unwrap_or(here);
    let start = match cli.path {
        Some(p) => std::fs::canonicalize(&p).unwrap_or_else(|_| here.join(p)),
        None => here,
    };
    let mut app = App::new(Arc::new(LocalFs), &start, State::path(), Settings::path());
    let result = files::tui::run(&mut app);
    app.save_state()?;
    if let Some(f) = cli.cwd_file {
        std::fs::write(f, app.cwd.as_os_str().as_encoded_bytes())?;
    }
    result
}
