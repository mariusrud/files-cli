//! What the preview column shows for a file: its first lines syntax-coloured in the terminal's
//! own 16 colours, or, for a binary, its kind and size. A cloud placeholder is never read: the
//! flag in its metadata is checked first (ADR `2026-12-07_cloud-placeholders-never-read`).
//!
//! Colour is bat's: its grammars (`two-face`, TOML and TypeScript included) and its `ansi` theme,
//! whose colours carry an ANSI palette index instead of RGB (`ansi`).

use std::path::Path;
use std::sync::OnceLock;

use tui_story::ratatui::style::{Color, Modifier, Style};
use tui_story::ratatui::text::{Line, Span};
use two_face::re_exports::syntect::easy::HighlightLines;
use two_face::re_exports::syntect::highlighting::{self, FontStyle, Theme};
use two_face::re_exports::syntect::parsing::{SyntaxReference, SyntaxSet};
use two_face::re_exports::syntect::util::LinesWithEndings;
use two_face::theme::{EmbeddedLazyThemeSet, EmbeddedThemeName};

use crate::fs::{Cloud, Fs, Kind, Meta};

/// About this many lines are previewed.
pub const MAX_LINES: usize = 1000;
/// Bytes read at most for a preview.
const MAX_BYTES: usize = 256 * 1024;
/// A NUL in this many first bytes makes a file binary.
const SNIFF: usize = 8 * 1024;

/// The preview column's content for one item.
pub enum Body {
    /// A folder: the column shows its listing.
    Folder,
    Text(Vec<Line<'static>>),
    /// Shown as its kind and size, never its bytes.
    Binary,
    /// Online only, a file or a folder: not read (nor listed), so nothing to show but what
    /// metadata says.
    Placeholder,
    Unreadable(String),
}

/// One item as the preview and info show it.
pub struct Look {
    pub meta: Result<Meta, String>,
    pub body: Body,
}

/// Looks at `path`: metadata first, and its content only when that says it is here.
pub fn look(fs: &dyn Fs, path: &Path) -> Look {
    let meta = match fs.meta(path) {
        Ok(m) => m,
        Err(e) => return Look { meta: Err(e.to_string()), body: Body::Unreadable(e.to_string()) },
    };
    let body = match (meta.kind, meta.cloud) {
        (_, Cloud::Placeholder) => Body::Placeholder,
        (Kind::Dir, _) => Body::Folder,
        (Kind::Other, _) => Body::Binary,
        (Kind::File, _) => match fs.read_head(path, MAX_BYTES) {
            Ok(bytes) => text_or_binary(path, &bytes),
            Err(e) => Body::Unreadable(e.to_string()),
        },
    };
    Look { meta: Ok(meta), body }
}

fn text_or_binary(path: &Path, bytes: &[u8]) -> Body {
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return Body::Binary;
    }
    let text = String::from_utf8_lossy(bytes);
    let head: String = LinesWithEndings::from(&text).take(MAX_LINES).collect();
    Body::Text(highlight(path, &head))
}

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(two_face::syntax::extra_newlines)
}

fn theme() -> &'static Theme {
    static T: OnceLock<EmbeddedLazyThemeSet> = OnceLock::new();
    T.get_or_init(two_face::theme::extra).get(EmbeddedThemeName::Ansi)
}

/// The grammar from the name, else the first line (a shebang); plain text otherwise.
fn syntax_for<'a>(ss: &'a SyntaxSet, path: &Path, text: &str) -> &'a SyntaxReference {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.extension()
        .and_then(|e| ss.find_syntax_by_extension(&e.to_string_lossy()))
        .or_else(|| ss.find_syntax_by_extension(&name))
        .or_else(|| ss.find_syntax_by_first_line(text.lines().next().unwrap_or("")))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

fn highlight(path: &Path, text: &str) -> Vec<Line<'static>> {
    let ss = syntaxes();
    let mut h = HighlightLines::new(syntax_for(ss, path, text), theme());
    let mut out = Vec::new();
    for line in LinesWithEndings::from(text) {
        let spans = match h.highlight_line(line, ss) {
            Ok(regions) => regions.into_iter().map(|(st, s)| Span::styled(clean(s), style(st))).collect(),
            Err(_) => vec![Span::raw(clean(line))],
        };
        out.push(Line::from(spans));
    }
    out
}

/// Tabs as four spaces; line ends and other control characters dropped.
fn clean(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\t' => Some("    ".to_string()),
            c if c.is_control() => None,
            c => Some(c.to_string()),
        })
        .collect()
}

fn style(st: highlighting::Style) -> Style {
    let mut s = Style::new();
    if let Some(c) = ansi(st.foreground) {
        s = s.fg(c);
    }
    if st.font_style.contains(FontStyle::BOLD) {
        s = s.add_modifier(Modifier::BOLD);
    }
    if st.font_style.contains(FontStyle::ITALIC) {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if st.font_style.contains(FontStyle::UNDERLINE) {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    s
}

/// bat's encoding in its `ansi` theme: alpha 0 means "palette index in red", alpha 1 the
/// terminal's default colour. Only the 16 named colours come out; anything else is default.
fn ansi(c: highlighting::Color) -> Option<Color> {
    if c.a != 0 {
        return None;
    }
    Some(match c.r {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        15 => Color::White,
        _ => return None,
    })
}

/// Sizes as Finder gives them: decimal units.
pub fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64 / 1000.0;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v < 10.0 { format!("{v:.1} {}", UNITS[u]) } else { format!("{v:.0} {}", UNITS[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_finder_gives_them() {
        assert_eq!(size_label(999), "999 bytes");
        assert_eq!(size_label(52_793), "53 KB");
        assert_eq!(size_label(1_260_000), "1.3 MB");
    }
}
