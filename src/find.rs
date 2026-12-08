//! `f` finds by name (Spotlight, then `f` again: a walk of the open folder's tree), a typed `/` or
//! `~` path jumps straight there, and `F` searches contents with ripgrep. Searches run off the UI
//! thread (`App::search`); choosing a result jumps to it (`App::jump_to`).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use tui_story::keys::{Exit, exit};
use tui_story::list::{List, Step};
use tui_story::paths;
use tui_story::ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::actions::{ACTIONS, Action};
use crate::app::{App, Overlay};
use crate::fs::Hit;
use crate::settings;
use tui_story::Field;

/// The most results a search keeps; the rest are cut, and the view says so.
pub const MAX: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// By name, through Spotlight, across the disk.
    Spotlight,
    /// By name, walking the tree under `FindView::root`.
    Walk,
    /// Contents, under `FindView::root`.
    Contents,
}

/// One result: a path, and for content search the line that matched.
#[derive(Debug, Clone)]
pub struct Found {
    pub path: PathBuf,
    pub line: Option<(u64, String)>,
}

pub struct FindView {
    pub mode: Mode,
    /// The folder open when the find started: what a walk or content search covers.
    pub root: PathBuf,
    pub query: Field,
    /// Typing the query; otherwise moving through the results.
    pub editing: bool,
    /// `None` until a search has landed.
    pub results: Option<Result<Vec<Found>, String>>,
    /// The cursor over the results.
    pub list: List,
    pub searching: bool,
}

impl FindView {
    pub fn new(mode: Mode, root: PathBuf) -> FindView {
        let query = Field::default().for_paths(&paths::home());
        FindView { mode, root, query, editing: true, results: None, list: List::new(0), searching: false }
    }

    /// The highlighted result's index.
    pub fn sel(&self) -> usize {
        self.list.selected().unwrap_or(0)
    }

    pub fn found(&self) -> &[Found] {
        match &self.results {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    /// A typed absolute or `~` path: Enter goes there rather than searching.
    pub fn is_path(&self) -> bool {
        self.mode != Mode::Contents && (self.query.as_str().starts_with('/') || self.query.as_str().starts_with('~'))
    }
}

impl App {
    pub(crate) fn open_find(&mut self, mode: Mode) {
        self.overlay = Some(Overlay::Find(FindView::new(mode, self.cwd.clone())));
    }

    pub(crate) fn find_key(&mut self, mut v: FindView, k: KeyEvent) {
        if v.editing {
            match exit(ACTIONS, k, true) {
                Some(Exit::Quit) => {
                    self.stop_search();
                    self.quit = true;
                    return;
                }
                Some(Exit::Close) => return self.stop_search(),
                None => {}
            }
            match k.code {
                KeyCode::Enter if v.is_path() => return self.go_to_path(v.query.as_str()),
                KeyCode::Enter if !v.query.as_str().trim().is_empty() => {
                    v.editing = false;
                    self.search(&mut v);
                }
                _ => {
                    v.query.key(k);
                    self.copy_from(&mut v.query);
                }
            }
            self.overlay = Some(Overlay::Find(v));
            return;
        }
        if k.code == KeyCode::Backspace {
            v.editing = true;
            self.overlay = Some(Overlay::Find(v));
            return;
        }
        match v.list.key(ACTIONS, k, |_| true) {
            Step::Close => return self.stop_search(),
            Step::Quit => {
                self.stop_search();
                self.quit = true;
                return;
            }
            Step::Other(Action::Find) if v.mode == Mode::Spotlight => {
                v.mode = Mode::Walk;
                self.search(&mut v);
            }
            Step::Pick(_) | Step::Other(Action::Enter) => {
                if let Some(f) = v.found().get(v.sel()) {
                    let path = f.path.clone();
                    self.stop_search();
                    return self.jump_to(&path);
                }
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Find(v));
    }

    /// A typed path: into a folder, or to a file's folder with it highlighted.
    fn go_to_path(&mut self, typed: &str) {
        let path = settings::expand(typed.trim());
        if self.fs.is_dir(&path) {
            self.visit(path);
        } else if path.symlink_metadata().is_ok() {
            self.jump_to(&path);
        } else {
            self.status.error(format!("No such file or folder: {typed}"));
        }
    }
}

/// How a result reads: relative to the searched folder when under it, else from `~`.
pub fn label(f: &Found, root: &Path) -> String {
    let p = match f.path.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => crate::state::tilde(&f.path),
    };
    match &f.line {
        Some((n, text)) => format!("{p}:{n}  {}", text.trim()),
        None => p,
    }
}

/// Spotlight results first under `near` (the open folder), then home, then the rest; shallow
/// before deep.
pub fn rank(mut v: Vec<PathBuf>, near: &Path, home: &Path) -> Vec<PathBuf> {
    v.sort_by_key(|p| {
        let tier = if p.starts_with(near) {
            0
        } else if p.starts_with(home) {
            1
        } else {
            2
        };
        (tier, p.components().count())
    });
    v
}

/// The name walk behind `Fs::walk`. Nothing is ignored (hidden, `.gitignore`d, `.ignore`d), and
/// so no ignore file is ever read: a walk reads directory entries only, never content, so a
/// cloud placeholder is safe.
pub fn walk(root: &Path, name: &str, stop: &AtomicBool) -> Vec<PathBuf> {
    let name = name.to_lowercase();
    let mut out = Vec::new();
    let walker = ignore::WalkBuilder::new(root).standard_filters(false).parents(false).follow_links(false).build();
    for e in walker.flatten() {
        if stop.load(Ordering::Relaxed) || out.len() >= MAX {
            break;
        }
        if e.depth() > 0 && e.file_name().to_string_lossy().to_lowercase().contains(&name) {
            out.push(e.into_path());
        }
    }
    out
}

/// Kills a child search when dropped: on a stop, at the cap, or on an error.
struct Reaped(Child);
impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Reads a child's stdout line by line (NUL-free lines), up to `MAX` kept results.
fn lines_of<T>(
    cmd: &mut Command,
    stop: &AtomicBool,
    mut keep: impl FnMut(&str) -> Option<T>,
) -> anyhow::Result<Vec<T>> {
    let mut child = Reaped(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let out = child.0.stdout.take().expect("piped");
    let mut v = Vec::new();
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { continue };
        if stop.load(Ordering::Relaxed) || v.len() >= MAX {
            break;
        }
        if let Some(t) = keep(&line) {
            v.push(t);
        }
    }
    Ok(v)
}

/// `mdfind -name`: Spotlight's case-insensitive name match across indexed volumes.
pub fn mdfind(name: &str, stop: &AtomicBool) -> anyhow::Result<Vec<PathBuf>> {
    lines_of(Command::new("mdfind").arg("-name").arg(name), stop, |l| Some(PathBuf::from(l)))
}

/// ripgrep for a fixed string under `root`. Refuses unless the I/O guard holds, which ripgrep
/// inherits (ticket 01): a placeholder then fails with `EDEADLK` instead of downloading, and that
/// per-file error, like every other, goes to a closed stderr.
pub fn rg(root: &Path, text: &str, stop: &AtomicBool) -> anyhow::Result<Vec<Hit>> {
    if !crate::fs::io_guarded() {
        anyhow::bail!("content search needs the I/O guard, so cloud files can't download");
    }
    let mut cmd = Command::new("rg");
    cmd.args(["--null", "--line-number", "--no-heading", "--with-filename", "--color", "never"])
        .args(["--fixed-strings", "--smart-case", "--hidden", "--glob", "!.git/", "--max-columns", "300"])
        .args(["--max-columns-preview", "-e"])
        .arg(text)
        .arg(root);
    lines_of(&mut cmd, stop, |l| {
        // `path\0line:text`
        let (path, rest) = l.split_once('\0')?;
        let (n, text) = rest.split_once(':')?;
        Some(Hit { path: PathBuf::from(path), line: n.parse().ok()?, text: text.to_string() })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_results_rank_near_first_then_home_then_shallow() {
        let p = |s: &str| PathBuf::from(s);
        let v = vec![
            p("/opt/x/report"),
            p("/Users/me/a/b/report"),
            p("/Users/me/w/report"),
            p("/Users/me/w/d/report"),
            p("/report"),
        ];
        let got = rank(v, &p("/Users/me/w"), &p("/Users/me"));
        assert_eq!(
            got,
            [
                p("/Users/me/w/report"),
                p("/Users/me/w/d/report"),
                p("/Users/me/a/b/report"),
                p("/report"),
                p("/opt/x/report")
            ]
        );
    }
}
