//! Runtime state: where the app was and the choices it remembers. Lives in
//! `~/.local/state/files/state.json` (`FILES_STATE_DIR` overrides). Settings live apart, in
//! `settings.rs`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::listing::Sort;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub last_dir: Option<PathBuf>,
    pub show_keys: bool,
    /// The sort and hidden files apply to every folder (no per-folder memory).
    pub sort: Sort,
    pub show_hidden: bool,
}

impl Default for State {
    fn default() -> Self {
        State { last_dir: None, show_keys: true, sort: Sort::Name, show_hidden: false }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

impl State {
    pub fn path() -> PathBuf {
        std::env::var_os("FILES_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local/state/files"))
            .join("state.json")
    }

    /// State is a convenience: an unreadable file just means a fresh start.
    pub fn load_from(p: &Path) -> State {
        std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save_to(&self, p: &Path) -> Result<()> {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// `~/x` for a path under home, as the status line and `C` show it.
pub fn tilde(p: &Path) -> String {
    let h = home();
    match p.strip_prefix(&h) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}
