//! What a folder's listing shows: which rows (hidden files, the `/` filter) in which order (the
//! sort), and the extra field the sort brings to the current column. Pure functions over `Entry`,
//! which the listing thread and `App` call, and the keys that type the filter.

use std::cmp::Ordering;
use std::time::SystemTime;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

use crate::actions::{self, Action};
use crate::app::App;
use crate::fs::Entry;
use crate::text::Edit;

/// The sort `t` cycles. Folders always come first; ties fall back to natural name order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    #[default]
    Name,
    /// Date modified, newest first (as Finder's column sorts it).
    Date,
    /// Largest first; folders have no size here, so they stay in name order.
    Size,
    /// By extension.
    Kind,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Name => Sort::Date,
            Sort::Date => Sort::Size,
            Sort::Size => Sort::Kind,
            Sort::Kind => Sort::Name,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Date => "date modified",
            Sort::Size => "size",
            Sort::Kind => "kind",
        }
    }

    /// Whether rows need `Fs::stat` (size and date) for this sort.
    pub fn needs_stat(self) -> bool {
        matches!(self, Sort::Date | Sort::Size)
    }

    /// Folders stay on top by name and kind, as Finder keeps them; by date they mix in, so the
    /// newest item leads whatever it is, and by size they go last, having no size of their own.
    fn cmp(self, a: &Entry, b: &Entry) -> Ordering {
        let folders_first = b.is_dir().cmp(&a.is_dir());
        let by = match self {
            Sort::Name => folders_first,
            Sort::Date => b.modified.cmp(&a.modified),
            // Both folders (the reverse put any folder last) compare by name: a folder's own size is noise.
            Sort::Size if a.is_dir() || b.is_dir() => folders_first.reverse(),
            Sort::Size => b.size.cmp(&a.size),
            Sort::Kind => folders_first.then_with(|| extension(&a.name).cmp(&extension(&b.name))),
        };
        by.then_with(|| natural(&a.name, &b.name))
    }
}

fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_lowercase(),
        _ => String::new(),
    }
}

/// Natural order, case-insensitive: digit runs compare as numbers, so `file2` comes before
/// `file10`. Ties fall back to the plain string so the order is total.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let (n, ni) = digits(x, i);
            let (m, mj) = digits(y, j);
            // By value: leading zeros dropped, then the longer run is larger, then the digits.
            let o = n.len().cmp(&m.len()).then_with(|| n.cmp(m));
            if o != Ordering::Equal {
                return o;
            }
            (i, j) = (ni, mj);
        } else if x[i].is_ascii() && y[j].is_ascii() {
            let o = x[i].to_ascii_lowercase().cmp(&y[j].to_ascii_lowercase());
            if o != Ordering::Equal {
                return o;
            }
            (i, j) = (i + 1, j + 1);
        } else {
            // Past ASCII: compare the rest case-insensitively as text.
            let o = a[i..].to_lowercase().cmp(&b[j..].to_lowercase());
            return o.then_with(|| a.cmp(b));
        }
    }
    (x.len() - i).cmp(&(y.len() - j)).then_with(|| a.cmp(b))
}

/// The digit run at `i` without leading zeros, and the index after it.
fn digits(s: &[u8], i: usize) -> (&[u8], usize) {
    let end = s[i..].iter().position(|c| !c.is_ascii_digit()).map_or(s.len(), |n| i + n);
    let run = &s[i..end];
    let first = run.iter().position(|&c| c != b'0').unwrap_or(run.len());
    (&run[first..], end)
}

/// A listing as the columns show it: dotfiles unless `hidden`, sorted.
pub fn prepare(mut v: Vec<Entry>, sort: Sort, hidden: bool) -> Vec<Entry> {
    if !hidden {
        v.retain(|e| !e.name.starts_with('.'));
    }
    v.sort_by(|a, b| sort.cmp(a, b));
    v
}

/// The extra field the current column shows for the active sort, if any.
pub fn extra(e: &Entry, sort: Sort) -> Option<String> {
    match sort {
        Sort::Date => Some(e.modified.map(date).unwrap_or_default()),
        Sort::Size if e.is_dir() => Some(String::new()),
        Sort::Size => Some(size(e.size)),
        Sort::Name | Sort::Kind => None,
    }
}

/// Decimal units, as Finder counts them.
pub fn size(n: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if n < 1000 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1000.0;
    let mut u = 0;
    while v >= 999.95 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    format!("{v:.1} {}", UNITS[u])
}

/// Local time, `YYYY-MM-DD HH:MM`.
pub fn date(t: SystemTime) -> String {
    let secs = match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as libc::time_t,
        Err(e) => -(e.duration().as_secs() as libc::time_t),
    };
    // SAFETY: localtime_r writes only into `tm`, which outlives the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
}

/// The `/` filter: a case-insensitive substring of the name.
pub fn matches(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

impl App {
    /// Keys while the `/` filter is typed: text edits it, Enter keeps it, Esc clears it.
    pub(crate) fn filter_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => self.clear_filter(),
            KeyCode::Enter => self.filtering = false,
            KeyCode::Up | KeyCode::Down => self.run(if k.code == KeyCode::Up { Action::Up } else { Action::Down }),
            _ => match self.filter.key(k) {
                Edit::Changed => self.refilter(),
                Edit::Moved => {}
                Edit::Ignored => {
                    if ctrl && actions::lookup(k) == Some(Action::Quit) {
                        self.quit = true;
                    }
                }
            },
        }
    }

    fn refilter(&mut self) {
        let cwd = self.cwd.clone();
        self.reshow(&cwd);
        self.request_preview();
    }

    /// Drops the filter (and leaves typing it), showing the whole open folder again.
    pub(crate) fn clear_filter(&mut self) {
        self.filtering = false;
        if !self.filter.is_empty() {
            self.filter.clear();
            self.refilter();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_finder_shows_them() {
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_000), "1.0 kB");
        assert_eq!(size(1_234_567), "1.2 MB");
        assert_eq!(size(999_999_999), "1.0 GB");
    }

    #[test]
    fn natural_order_reads_numbers_as_numbers() {
        let mut v = ["a10", "a2", "A1", "a02b", "b", "a"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["a", "A1", "a2", "a02b", "a10", "b"]);
    }
}
