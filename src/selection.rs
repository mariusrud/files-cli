//! The selection: a set of paths, so it survives changing folders and a verb can act on items
//! selected anywhere. Rows are matched to it by their full path. The range anchor is the row
//! `space` last touched.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::app::App;

#[derive(Default)]
pub struct Selection {
    paths: BTreeSet<PathBuf>,
    anchor: Option<PathBuf>,
}

impl Selection {
    pub fn contains(&self, p: &Path) -> bool {
        self.paths.contains(p)
    }
    pub fn len(&self) -> usize {
        self.paths.len()
    }
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    pub fn paths(&self) -> Vec<PathBuf> {
        self.paths.iter().cloned().collect()
    }
    pub fn clear(&mut self) {
        self.paths.clear();
        self.anchor = None;
    }
    /// An item was renamed: it stays selected under its new name.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        if self.paths.remove(from) {
            self.paths.insert(to.to_path_buf());
        }
    }
    fn toggle(&mut self, p: PathBuf) {
        if !self.paths.remove(&p) {
            self.paths.insert(p);
        }
    }
}

impl App {
    fn row_path(&self, i: usize) -> Option<PathBuf> {
        self.entries(&self.cwd).get(i).map(|e| self.cwd.join(&e.name))
    }

    fn rows_paths(&self) -> Vec<PathBuf> {
        self.entries(&self.cwd).iter().map(|e| self.cwd.join(&e.name)).collect()
    }

    /// `space`: select or unselect the highlighted row, set the anchor there, move down.
    pub(crate) fn select_toggle(&mut self) {
        let c = self.cursor();
        let Some(p) = self.row_path(c) else { return };
        self.selection.toggle(p.clone());
        self.selection.anchor = Some(p);
        self.move_to(c + 1);
    }

    /// `shift+space`: select every row from the anchor to the cursor. With no anchor in this
    /// folder, the highlighted row alone.
    pub(crate) fn select_range(&mut self) {
        let rows = self.rows_paths();
        let c = self.cursor();
        let a = self.selection.anchor.as_ref().and_then(|a| rows.iter().position(|r| r == a)).unwrap_or(c);
        let (lo, hi) = (a.min(c), a.max(c));
        self.selection.paths.extend(rows.into_iter().skip(lo).take(hi + 1 - lo));
    }

    /// `J`/`K`: select the highlighted row, move, and select the row arrived at.
    pub(crate) fn select_move(&mut self, down: bool) {
        let c = self.cursor();
        let Some(p) = self.row_path(c) else { return };
        self.selection.paths.insert(p);
        let to = if down { c + 1 } else { c.saturating_sub(1) };
        self.move_to(to);
        if let Some(p) = self.row_path(self.cursor()) {
            self.selection.paths.insert(p);
        }
    }

    /// `a`: every row here. `A`: every row here flips.
    pub(crate) fn select_all(&mut self, invert: bool) {
        for p in self.rows_paths() {
            if invert {
                self.selection.toggle(p);
            } else {
                self.selection.paths.insert(p);
            }
        }
    }

    /// What a verb acts on: the selection, else the highlighted row.
    pub fn targets(&self) -> Vec<PathBuf> {
        if self.selection.is_empty() { self.selected_path().into_iter().collect() } else { self.selection.paths() }
    }
}
