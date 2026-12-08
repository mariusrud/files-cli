//! Settings: the choices made on the settings page (`,`), kept where `Settings::path` says and
//! saved the moment they change. Runtime state (the sort,
//! hidden files, the key bar) lives apart, in `state.rs`. Today the page holds the favorites.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tui_story::keys::{Exit, Universal, exit};
use tui_story::list::{List, Step};
use tui_story::paths;
use tui_story::ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::actions::{ACTIONS, Action};
use crate::app::{App, Overlay};
use crate::fs::Fs;
use tui_story::Field;
use tui_story::natural;

/// Favorites `1`–`9`.
pub const FAVORITES: usize = 9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folder paths for `1`–`9`, in order; `~` is home, an empty one is unset, and one `*` in the
    /// last part matches the first folder it fits (Google Drive's folder carries the account).
    pub favorites: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let favorites = [
            "~",
            "~/Desktop",
            "~/Downloads",
            "~/Developer",
            "~/Projects",
            "~/Library/Mobile Documents/com~apple~CloudDocs",
            "~/Library/CloudStorage/GoogleDrive-*",
        ];
        Settings { favorites: favorites.map(String::from).to_vec() }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        std::env::var_os("FILES_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| paths::home().join(".config/files"))
            .join("settings.toml")
    }

    /// A missing or unreadable file means the defaults.
    pub fn load_from(p: &Path) -> Settings {
        std::fs::read_to_string(p).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save_to(&self, p: &Path) -> Result<()> {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(p, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Favorite `n` (1–9) as typed, empty when unset.
    pub fn favorite(&self, n: usize) -> &str {
        self.favorites.get(n.wrapping_sub(1)).map(String::as_str).unwrap_or("")
    }

    pub fn set_favorite(&mut self, n: usize, value: &str) {
        if self.favorites.len() < n {
            self.favorites.resize(n, String::new());
        }
        self.favorites[n - 1] = value.trim().to_string();
    }
}

/// A typed path with `~` for home.
pub fn expand(p: &str) -> PathBuf {
    match p {
        "~" => paths::home(),
        f => match f.strip_prefix("~/") {
            Some(rest) => paths::home().join(rest),
            None => PathBuf::from(f),
        },
    }
}

/// Where a favorite points, when that folder exists.
pub fn resolve(fs: &dyn Fs, favorite: &str) -> Option<PathBuf> {
    if favorite.is_empty() {
        return None;
    }
    let path = expand(favorite);
    let name = path.file_name()?.to_string_lossy().into_owned();
    let path = match name.split_once('*') {
        None => path,
        Some((pre, post)) => {
            let parent = path.parent()?;
            let mut fits: Vec<String> = fs
                .list(parent)
                .ok()?
                .into_iter()
                .filter(|e| e.is_dir() && e.name.len() >= pre.len() + post.len())
                .map(|e| e.name)
                .filter(|n| n.starts_with(pre) && n.ends_with(post))
                .collect();
            fits.sort_by(|a, b| natural(a, b));
            parent.join(fits.first()?)
        }
    };
    fs.is_dir(&path).then_some(path)
}

/// The settings page: the highlighted favorite (a `tui-story` list over `FAVORITES` rows) and the
/// path being typed into it.
pub struct SettingsView {
    pub list: List,
    pub editing: Option<Field>,
}

impl SettingsView {
    pub fn new() -> SettingsView {
        SettingsView { list: List::new(FAVORITES).closing(&[Universal::Settings, Universal::Parent]), editing: None }
    }

    /// The highlighted favorite's index, 0 for `1`.
    pub fn sel(&self) -> usize {
        self.list.selected().unwrap_or(0)
    }
}

impl Default for SettingsView {
    fn default() -> Self {
        SettingsView::new()
    }
}

impl App {
    /// The settings page: `j`/`k` pick a favorite, Enter edits it (Enter saves, Esc cancels; a
    /// pasted path is read as any form of path), Esc or `,` closes. A change is saved at once.
    pub(crate) fn settings_key(&mut self, mut v: SettingsView, k: KeyEvent) {
        if let Some(field) = &mut v.editing {
            match exit(ACTIONS, k, true) {
                Some(Exit::Quit) => {
                    self.quit = true;
                    return;
                }
                Some(Exit::Close) => v.editing = None,
                None if k.code == KeyCode::Enter => {
                    let value = v.editing.take().unwrap_or_default();
                    self.settings.set_favorite(v.sel() + 1, value.as_str());
                    match self.settings.save_to(&self.settings_path) {
                        Ok(()) => self.status.info("Saved"),
                        Err(e) => self.status.error(format!("Saving settings: {e:#}")),
                    }
                }
                None => {
                    field.key(k);
                    self.copy_from(field);
                }
            }
            self.overlay = Some(Overlay::Settings(v));
            return;
        }
        match v.list.key(ACTIONS, k, |_| true) {
            Step::Close => return,
            Step::Quit => {
                self.quit = true;
                return;
            }
            Step::Pick(_) | Step::Other(Action::Enter) => {
                let home = paths::home();
                v.editing = Some(Field::new(self.settings.favorite(v.sel() + 1)).for_paths(&home));
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Settings(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::LocalFs;

    #[test]
    fn a_star_matches_the_first_folder_that_fits_and_nothing_else_resolves_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("GoogleDrive-me@example.com")).unwrap();
        std::fs::write(root.join("GoogleDrive-file"), "").unwrap();
        let glob = format!("{}/GoogleDrive-*", root.display());
        assert_eq!(resolve(&LocalFs, &glob), Some(root.join("GoogleDrive-me@example.com")));
        assert_eq!(resolve(&LocalFs, &format!("{}/Dropbox-*", root.display())), None);
        assert_eq!(resolve(&LocalFs, &format!("{}/nope", root.display())), None);
        assert_eq!(resolve(&LocalFs, ""), None);
    }
}
