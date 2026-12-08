//! The app's clipboard of items (not the macOS pasteboard), paste, and `C`'s path copy. A paste
//! hands its items to a background job (`jobs.rs`); only the into-itself check, a comparison of
//! paths, runs here.

use std::path::PathBuf;

use crate::app::App;
use crate::jobs::Job;
use tui_story::paths;

pub struct Clip {
    pub cut: bool,
    pub items: Vec<PathBuf>,
}

impl App {
    /// `c` / `x`: the selection, else the highlighted row, onto the clipboard. The selection
    /// clears: it is on the clipboard now.
    pub(crate) fn clip(&mut self, cut: bool) {
        self.clip_these(cut, self.targets());
    }

    pub(crate) fn clip_these(&mut self, cut: bool, items: Vec<PathBuf>) {
        if items.is_empty() {
            return;
        }
        self.selection.clear();
        self.clipboard = Some(Clip { cut, items });
    }

    /// `v` (into the folder you're in) / `V` (into the highlighted folder): pastes the clipboard;
    /// with nothing on it, moves the selection there. A cut clipboard empties once pasted.
    pub(crate) fn paste(&mut self, into_highlighted: bool) {
        let dest = if into_highlighted {
            match self.selected().filter(|e| e.is_dir()) {
                Some(e) => self.cwd.join(&e.name),
                None => return,
            }
        } else {
            self.cwd.clone()
        };
        let (items, moving, from_clipboard) = match &self.clipboard {
            Some(c) => (c.items.clone(), c.cut, true),
            None if !self.selection.is_empty() => (self.selection.paths(), true, false),
            None => return,
        };
        if let Some(bad) = items.iter().find(|i| dest.starts_with(i)) {
            let name = bad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.status.error(format!("Can't put {name} inside itself"));
            return;
        }
        if from_clipboard && moving {
            self.clipboard = None;
        }
        if !from_clipboard {
            self.selection.clear();
        }
        self.jobs.start(if moving { Job::Move { items, dest } } else { Job::Copy { items, dest } });
    }

    /// `C`: the paths of the selection, else the highlighted row, onto the macOS pasteboard as
    /// `tui_story::paths::write` puts them (one per line, `~` for home).
    pub(crate) fn copy_path(&mut self) {
        let items = self.targets();
        self.copy_paths(if items.is_empty() { vec![self.cwd.clone()] } else { items });
    }

    pub(crate) fn copy_paths(&mut self, items: Vec<PathBuf>) {
        let text = paths::write(&items, &paths::home());
        self.status.info(if items.len() == 1 {
            format!("Copied {text}")
        } else {
            format!("Copied {} paths", items.len())
        });
        // `pbcopy` can wait on the pasteboard: a job, so the keys keep answering.
        self.jobs.start(Job::Pasteboard { text });
    }

    /// Cmd-C or Cmd-X in a text field: what it copied onto the macOS pasteboard, as a job.
    pub(crate) fn copy_from(&mut self, field: &mut tui_story::Field) {
        if let Some(text) = field.take_copied() {
            self.jobs.start(Job::Pasteboard { text });
        }
    }

    /// What the status line says the clipboard holds: "2 copied", "1 cut".
    pub fn clipboard_status(&self) -> Option<String> {
        self.clipboard.as_ref().map(|c| format!("{} {}", c.items.len(), if c.cut { "cut" } else { "copied" }))
    }
}
