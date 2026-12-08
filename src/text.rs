//! One-line text editing, shared by every field that takes typing (rename and new, the `/` filter,
//! find, settings), so each one moves and deletes the same way a Mac text field does.
//!
//! Option (Alt) works by word and Cmd (Super) by line, as in Finder's own fields; the readline keys
//! do the same in a terminal that doesn't report Cmd. A word is a run of letters and digits, so
//! `_`, `-`, `.` and spaces all end one: Option-Left in `2026-11-27_GigLive_Reel3_v2.mp4` stops at
//! `mp4`, `v2`, `Reel3`, ….

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthStr;

/// The text and where the cursor sits in it (a byte offset, always on a character boundary).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Field {
    text: String,
    at: usize,
}

/// What a key did to a field. `Ignored` leaves the key to the caller (Enter, Esc, Up, Down, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Changed,
    Moved,
    Ignored,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

impl Field {
    /// The text with the cursor at its end.
    pub fn new(text: impl Into<String>) -> Field {
        let text = text.into();
        Field { at: text.len(), text }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.at = 0;
    }

    /// The text left of the cursor.
    pub fn before(&self) -> &str {
        &self.text[..self.at]
    }

    fn prev(&self, i: usize) -> usize {
        self.text[..i].char_indices().next_back().map_or(0, |(j, _)| j)
    }

    fn next(&self, i: usize) -> usize {
        self.text[i..].chars().next().map_or(i, |c| i + c.len_utf8())
    }

    /// Start of the word left of `i`: back over separators, then over the word.
    fn word_left(&self, mut i: usize) -> usize {
        while i > 0 && !self.text[..i].chars().next_back().is_some_and(is_word) {
            i = self.prev(i);
        }
        while i > 0 && self.text[..i].chars().next_back().is_some_and(is_word) {
            i = self.prev(i);
        }
        i
    }

    /// End of the word right of `i`: over separators, then over the word.
    fn word_right(&self, mut i: usize) -> usize {
        while i < self.text.len() && !self.text[i..].chars().next().is_some_and(is_word) {
            i = self.next(i);
        }
        while i < self.text.len() && self.text[i..].chars().next().is_some_and(is_word) {
            i = self.next(i);
        }
        i
    }

    fn go(&mut self, to: usize) -> Edit {
        self.at = to;
        Edit::Moved
    }

    /// Deletes between the cursor and `to` (either side), leaving the cursor at the lower end.
    fn cut(&mut self, to: usize) -> Edit {
        let (a, b) = if to < self.at { (to, self.at) } else { (self.at, to) };
        if a == b {
            return Edit::Moved;
        }
        self.text.replace_range(a..b, "");
        self.at = a;
        Edit::Changed
    }

    /// Applies one key: typing, moving (by character, word or line) and deleting (the same).
    pub fn key(&mut self, k: KeyEvent) -> Edit {
        let m = k.modifiers;
        let ctrl = m.contains(KeyModifiers::CONTROL);
        let alt = m.contains(KeyModifiers::ALT);
        let cmd = m.contains(KeyModifiers::SUPER);
        let (start, end) = (0, self.text.len());
        match k.code {
            KeyCode::Left if cmd => self.go(start),
            KeyCode::Right if cmd => self.go(end),
            KeyCode::Left if alt || ctrl => self.go(self.word_left(self.at)),
            KeyCode::Right if alt || ctrl => self.go(self.word_right(self.at)),
            KeyCode::Left => self.go(self.prev(self.at)),
            KeyCode::Right => self.go(self.next(self.at)),
            KeyCode::Home => self.go(start),
            KeyCode::End => self.go(end),
            KeyCode::Backspace if cmd => self.cut(start),
            KeyCode::Backspace if alt || ctrl => self.cut(self.word_left(self.at)),
            KeyCode::Backspace => self.cut(self.prev(self.at)),
            KeyCode::Delete if cmd => self.cut(end),
            KeyCode::Delete if alt || ctrl => self.cut(self.word_right(self.at)),
            KeyCode::Delete => self.cut(self.next(self.at)),
            KeyCode::Char(c) if ctrl => match c {
                'a' => self.go(start),
                'e' => self.go(end),
                'b' => self.go(self.prev(self.at)),
                'f' => self.go(self.next(self.at)),
                'u' => self.cut(start),
                'k' => self.cut(end),
                'w' => self.cut(self.word_left(self.at)),
                'd' => self.cut(self.next(self.at)),
                'h' => self.cut(self.prev(self.at)),
                _ => Edit::Ignored,
            },
            KeyCode::Char(c) if alt => match c {
                'b' => self.go(self.word_left(self.at)),
                'f' => self.go(self.word_right(self.at)),
                'd' => self.cut(self.word_right(self.at)),
                _ => Edit::Ignored,
            },
            KeyCode::Char(_) if cmd => Edit::Ignored,
            KeyCode::Char(c) => {
                self.text.insert(self.at, c);
                self.at += c.len_utf8();
                Edit::Changed
            }
            _ => Edit::Ignored,
        }
    }

    /// What fits in `width` columns, scrolled so the cursor shows, and the cursor's column in it.
    /// A cut-off start shows as `…`.
    pub fn view(&self, width: usize) -> (String, usize) {
        if self.text.width() < width {
            return (self.text.clone(), self.before().width());
        }
        // Start far enough right that the cursor (one column past the text left of it) fits.
        let mut from = 0;
        while from < self.at && 1 + self.text[from..self.at].width() + 1 > width {
            from = self.next(from);
        }
        let lead = if from > 0 { "…" } else { "" };
        let mut shown = String::from(lead);
        for c in self.text[from..].chars() {
            if shown.width() + c.to_string().width() >= width {
                break;
            }
            shown.push(c);
        }
        (shown, lead.width() + self.text[from..self.at].width())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "2026-11-27_GigLive_Reel3_v2.mp4";

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }
    fn plain(code: KeyCode) -> KeyEvent {
        k(code, KeyModifiers::NONE)
    }
    fn alt(code: KeyCode) -> KeyEvent {
        k(code, KeyModifiers::ALT)
    }
    fn cmd(code: KeyCode) -> KeyEvent {
        k(code, KeyModifiers::SUPER)
    }
    fn ctrl(c: char) -> KeyEvent {
        k(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    /// The text with `|` at the cursor.
    fn shown(f: &Field) -> String {
        format!("{}|{}", f.before(), &f.as_str()[f.before().len()..])
    }
    fn after(keys: &[KeyEvent]) -> String {
        let mut f = Field::new(NAME);
        for &key in keys {
            f.key(key);
        }
        shown(&f)
    }

    #[test]
    fn arrows_move_by_character_and_typing_goes_in_at_the_cursor() {
        let mut f = Field::new("ab");
        assert_eq!(f.key(plain(KeyCode::Left)), Edit::Moved);
        assert_eq!(f.key(plain(KeyCode::Char('x'))), Edit::Changed);
        assert_eq!(shown(&f), "ax|b");
        f.key(plain(KeyCode::Right));
        f.key(plain(KeyCode::Right));
        assert_eq!(shown(&f), "axb|", "stops at the end");
    }

    #[test]
    fn option_arrows_jump_words_that_punctuation_ends() {
        let l = alt(KeyCode::Left);
        assert_eq!(after(&[l]), "2026-11-27_GigLive_Reel3_v2.|mp4");
        assert_eq!(after(&[l, l]), "2026-11-27_GigLive_Reel3_|v2.mp4");
        assert_eq!(after(&[l, l, l]), "2026-11-27_GigLive_|Reel3_v2.mp4");
        let r = alt(KeyCode::Right);
        assert_eq!(after(&[cmd(KeyCode::Left), r, r]), "2026-11|-27_GigLive_Reel3_v2.mp4");
        // The readline spellings do the same.
        assert_eq!(after(&[k(KeyCode::Char('b'), KeyModifiers::ALT)]), after(&[l]));
        assert_eq!(after(&[k(KeyCode::Left, KeyModifiers::CONTROL)]), after(&[l]));
    }

    #[test]
    fn cmd_arrows_home_end_and_ctrl_a_e_go_to_the_ends() {
        let start = format!("|{NAME}");
        let end = format!("{NAME}|");
        assert_eq!(after(&[cmd(KeyCode::Left)]), start);
        assert_eq!(after(&[plain(KeyCode::Home)]), start);
        assert_eq!(after(&[ctrl('a')]), start);
        assert_eq!(after(&[ctrl('a'), cmd(KeyCode::Right)]), end);
        assert_eq!(after(&[ctrl('a'), plain(KeyCode::End)]), end);
        assert_eq!(after(&[ctrl('a'), ctrl('e')]), end);
    }

    #[test]
    fn deleting_works_by_character_word_and_line_on_either_side() {
        let l = alt(KeyCode::Left);
        // Fix "Reel3" to "Reel4": two words back, one forward, backspace, type.
        let fixed = after(&[l, l, l, alt(KeyCode::Right), plain(KeyCode::Backspace), plain(KeyCode::Char('4'))]);
        assert_eq!(fixed, "2026-11-27_GigLive_Reel4|_v2.mp4");
        assert_eq!(after(&[alt(KeyCode::Backspace)]), "2026-11-27_GigLive_Reel3_v2.|");
        assert_eq!(after(&[ctrl('w')]), "2026-11-27_GigLive_Reel3_v2.|");
        assert_eq!(after(&[l, cmd(KeyCode::Backspace)]), "|mp4");
        assert_eq!(after(&[l, ctrl('u')]), "|mp4");
        assert_eq!(after(&[l, l, ctrl('k')]), "2026-11-27_GigLive_Reel3_|");
        assert_eq!(after(&[l, l, cmd(KeyCode::Delete)]), "2026-11-27_GigLive_Reel3_|");
        assert_eq!(after(&[l, l, alt(KeyCode::Delete)]), "2026-11-27_GigLive_Reel3_|.mp4");
        assert_eq!(after(&[l, plain(KeyCode::Delete)]), "2026-11-27_GigLive_Reel3_v2.|p4");
    }

    #[test]
    fn keys_a_field_has_no_use_for_go_to_the_caller() {
        let mut f = Field::new("a");
        for key in [plain(KeyCode::Enter), plain(KeyCode::Esc), plain(KeyCode::Up), ctrl('c'), cmd(KeyCode::Char('a'))]
        {
            assert_eq!(f.key(key), Edit::Ignored, "{key:?}");
        }
        assert_eq!(f.as_str(), "a");
    }

    #[test]
    fn many_byte_characters_move_and_delete_whole() {
        let mut f = Field::new("ünï");
        f.key(plain(KeyCode::Left));
        f.key(plain(KeyCode::Backspace));
        assert_eq!(shown(&f), "ü|ï");
    }

    #[test]
    fn a_long_text_scrolls_to_keep_the_cursor_in_view() {
        let f = Field::new(NAME);
        let (s, col) = f.view(12);
        assert!(s.starts_with('…') && s.ends_with(".mp4"), "{s}");
        assert_eq!(col, s.width(), "cursor right after the text");
        let mut f = Field::new(NAME);
        f.key(cmd(KeyCode::Left));
        let (s, col) = f.view(12);
        assert!(s.starts_with("2026") && !s.starts_with('…'), "{s}");
        assert_eq!(col, 0);
        assert_eq!(Field::new("ab").view(12), ("ab".into(), 2));
    }
}
