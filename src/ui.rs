//! Drawing: three columns (parent | current | preview), the status line, the key bar and the
//! overlays. Terminal-native, as `atlas` is: the 16 ANSI colours only, no painted background, no
//! Nerd Font icons, and the real terminal cursor on the highlighted row.
//!
//! Below 100 columns the parent column hides; below 60 the preview hides too.

use std::path::Path;

use tui_story::ratatui::Frame;
use tui_story::ratatui::layout::{Constraint, Layout, Position, Rect};
use tui_story::ratatui::style::{Color, Modifier, Style, Stylize};
use tui_story::ratatui::text::{Line, Span};
use tui_story::ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use tui_story::Theme;
use tui_story::draw::{frame, popup};
use tui_story::list::{self, List};
use tui_story::{dialog, help, keybar, menu};

use crate::actions::ACTIONS;
use crate::app::{App, Listing, Overlay};
use crate::find;
use crate::fs::{Cloud, Entry, Kind, ListError};
use crate::listing;
use crate::preview::{Body, Look, size_label};
use crate::settings::{self, SettingsView};
use crate::state::tilde;

pub const PARENT_MIN_WIDTH: u16 = 100;
pub const PREVIEW_MIN_WIDTH: u16 = 60;

const DIR: Color = Color::Blue;
const DIM: Color = Color::DarkGray;
const LINK: Color = Color::Cyan;
const WARN: Color = Color::Yellow;
const SELECTED: Color = Color::Magenta;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let theme = Theme::default();
    let [main, status, keys] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(app.keybar.height())])
            .areas(area);
    app.rows = main.height as usize;
    let cursor = draw_columns(f, app, main);
    let cursor = draw_status(f, app, status, &theme).or(cursor);
    if app.keybar.shown() {
        keybar::draw(f, keys, &app.hints(), &theme);
    }
    // Out of `app` while drawn, so the crate's drawings can scroll it while files' read the rest.
    let mut overlay = app.overlay.take();
    let cursor = match &mut overlay {
        Some(Overlay::Menu(m)) => menu::draw(f, area, &mut m.menu, ACTIONS, &theme),
        Some(Overlay::Help(h)) => {
            help::draw(f, area, h, ACTIONS, |_| true, &theme);
            None
        }
        Some(Overlay::Jobs(l)) => draw_jobs(f, app, l, area, &theme),
        Some(Overlay::Settings(v)) => draw_settings(f, app, v, area, &theme),
        Some(Overlay::Find(v)) => draw_find(f, v, area, &theme),
        Some(Overlay::Confirm(v)) => Some(dialog::draw_confirm(f, area, &v.confirm, &theme)),
        Some(Overlay::Prompt(v)) => Some(dialog::draw_prompt(f, area, &v.prompt, &theme)),
        Some(Overlay::Conflict(v)) => Some(dialog::draw_choice(f, area, &v.choice, &theme)),
        None => cursor,
    };
    app.overlay = overlay;
    if let Some(p) = cursor {
        f.set_cursor_position(p);
    }
}

fn draw_columns(f: &mut Frame, app: &mut App, area: Rect) -> Option<Position> {
    let w = area.width;
    let (parent, current, preview) = if w >= PARENT_MIN_WIDTH {
        let [a, b, c] =
            Layout::horizontal([Constraint::Ratio(1, 5), Constraint::Ratio(2, 5), Constraint::Ratio(2, 5)]).areas(area);
        (Some(a), b, Some(c))
    } else if w >= PREVIEW_MIN_WIDTH {
        let [b, c] = Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(area);
        (None, b, Some(c))
    } else {
        (None, area, None)
    };
    if let (Some(r), Some(p)) = (parent, app.cwd.parent().map(Path::to_path_buf)) {
        let sel = app.cursor_in(&p);
        column(f, app, &p, r, Some(sel), false);
    }
    let cwd = app.cwd.clone();
    let sel = app.cursor();
    let cursor = column(f, app, &cwd, current, Some(sel), true);
    // `i` shows info; otherwise a folder previews its listing and a file its look.
    if let Some(r) = preview {
        let inner = Rect { width: r.width.saturating_sub(1), ..r };
        if app.info {
            draw_info(f, app, inner);
        } else if let Some(d) = app.preview_dir() {
            column(f, app, &d, r, None, false);
        } else {
            draw_look(f, app, inner);
        }
    }
    cursor
}

/// What a column says instead of rows: loading, a denial, gone, or empty.
pub fn notice(listing: Option<&Listing>) -> Option<Vec<String>> {
    Some(match listing {
        None | Some(Listing::Loading) => vec!["loading…".into()],
        Some(Listing::Failed(ListError::Privacy)) => vec![
            "No access: macOS privacy blocks this folder.".into(),
            "Give Rex Server Full Disk Access in System Settings › Privacy & Security.".into(),
        ],
        Some(Listing::Failed(ListError::Denied)) => vec!["Permission denied: you can't read this folder.".into()],
        Some(Listing::Failed(ListError::Gone)) => vec!["This folder is gone.".into()],
        Some(Listing::Failed(ListError::OnlineOnly)) => vec!["☁ This folder is online only, not downloaded.".into()],
        Some(Listing::Failed(ListError::Other(e))) => vec![e.clone()],
        Some(Listing::Ready(v)) if v.is_empty() => vec!["empty".into()],
        Some(Listing::Ready(_)) => return None,
    })
}

/// One column of rows. `sel` highlights a row; `focus` marks the current column, where the
/// terminal cursor goes. Returns the cursor's position.
fn column(f: &mut Frame, app: &mut App, dir: &Path, area: Rect, sel: Option<usize>, focus: bool) -> Option<Position> {
    // One space of gutter between columns.
    let inner = Rect { width: area.width.saturating_sub(1), ..area };
    if let Some(mut lines) = notice(app.listing(dir)) {
        if focus && !app.filter.is_empty() && lines == ["empty"] {
            lines = vec![format!("no match for /{}", app.filter.as_str())];
        }
        let style = if matches!(app.listing(dir), Some(Listing::Failed(_))) { WARN } else { DIM };
        let text: Vec<Line> = lines.into_iter().map(|l| Line::from(l).fg(style)).collect();
        f.render_widget(Paragraph::new(text).wrap(tui_story::ratatui::widgets::Wrap { trim: true }), inner);
        return None;
    }
    let h = inner.height as usize;
    let entries = app.entries(dir);
    let n = entries.len();
    // The current column carries the active sort's field (date or size), when it fits.
    let sort = app.state.sort;
    let extra = focus && inner.width >= 30;
    // Scroll only when the highlighted row would leave the view.
    let mut off = app.offsets.get(dir).copied().unwrap_or(0).min(n.saturating_sub(1));
    if let Some(s) = sel {
        if s < off {
            off = s;
        } else if h > 0 && s >= off + h {
            off = s + 1 - h;
        }
    }
    let lines: Vec<Line> = entries
        .iter()
        .enumerate()
        .skip(off)
        .take(h)
        .map(|(i, e)| {
            let picked = app.selection.contains(&dir.join(&e.name));
            let field = if extra { listing::extra(e, sort) } else { None };
            entry_line(e, field, inner.width as usize, sel == Some(i), picked)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    app.offsets.insert(dir.to_path_buf(), off);
    match sel {
        Some(s) if focus && s >= off && s < off + h => Some(Position::new(inner.x, inner.y + (s - off) as u16)),
        _ => None,
    }
}

fn dim(s: impl Into<String>) -> Line<'static> {
    Line::from(s.into()).fg(DIM)
}

/// A file's preview: its coloured first lines, or what it is when its bytes aren't shown.
fn draw_look(f: &mut Frame, app: &App, area: Rect) {
    if app.selected().is_none() {
        return;
    }
    let Some(look) = app.look() else {
        f.render_widget(Paragraph::new(dim("loading…")), area);
        return;
    };
    let about = |m: &Result<crate::fs::Meta, String>| match m {
        Ok(m) if m.kind == Kind::Dir => vec![Line::from(m.kind_name.clone())],
        Ok(m) => vec![Line::from(m.kind_name.clone()), Line::from(size_label(m.size))],
        Err(_) => vec![],
    };
    let lines = match &look.body {
        Body::Text(lines) => lines.clone(),
        Body::Binary => [about(&look.meta), vec![Line::from(""), dim("binary: contents not shown")]].concat(),
        Body::Placeholder => [
            vec![Line::from("☁ Online only").fg(LINK)],
            about(&look.meta),
            vec![Line::from(""), dim("Not downloaded, so not previewed."), dim("Enter › Download fetches it.")],
        ]
        .concat(),
        Body::Unreadable(e) => vec![Line::from(e.clone()).fg(WARN)],
        Body::Folder => vec![],
    };
    f.render_widget(Paragraph::new(lines), area);
}

/// `i`: what Finder's Get Info says, from metadata alone.
fn draw_info(f: &mut Frame, app: &App, area: Rect) {
    let (Some(e), Some(path)) = (app.selected(), app.selected_path()) else { return };
    let mut lines = vec![Line::from(e.name.clone()).bold(), Line::from("")];
    let row = |k: &str, v: String| Line::from(vec![Span::from(format!("{k:<10}")).fg(DIM), Span::from(v)]);
    match app.look() {
        None => lines.push(dim("loading…")),
        Some(Look { meta: Err(err), .. }) => lines.push(Line::from(err.clone()).fg(WARN)),
        Some(Look { meta: Ok(m), .. }) => {
            lines.push(row("Kind", m.kind_name.clone()));
            let size = if m.kind == Kind::Dir {
                match app.dir_size(&path) {
                    Some(n) => bytes_label(n),
                    None if m.cloud == Cloud::Placeholder => "online only".into(),
                    None => "calculating…".into(),
                }
            } else {
                bytes_label(m.size)
            };
            lines.push(row("Size", size));
            let parent = path.parent().map(tilde).unwrap_or_default();
            lines.push(row("Where", parent));
            lines.push(row("Created", date(m.created)));
            lines.push(row("Modified", date(m.modified)));
            if let Some(t) = &m.link {
                lines.push(row("Link to", t.display().to_string()));
            }
            match m.cloud {
                Cloud::Placeholder => lines.push(row("Cloud", "☁ online only, not downloaded".into())),
                Cloud::Downloaded => lines.push(row("Cloud", "downloaded".into())),
                Cloud::Local => {}
            }
        }
    }
    f.render_widget(Paragraph::new(lines).wrap(tui_story::ratatui::widgets::Wrap { trim: false }), area);
}

/// "53 KB (52,793 bytes)", or "999 bytes".
fn bytes_label(n: u64) -> String {
    if n < 1000 {
        return size_label(n);
    }
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{} ({grouped} bytes)", size_label(n))
}

fn date(t: Option<std::time::SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t).format("%-d %b %Y at %H:%M").to_string(),
        None => "unknown".into(),
    }
}

/// A row: folders in the folder colour with a trailing `/`, symlinks marked with `→`, cloud
/// placeholders with `☁`, and the sort's field right-aligned after the name. A selected row
/// (`picked`) is in the selection colour, bold.
fn entry_line(e: &Entry, field: Option<String>, width: usize, selected: bool, picked: bool) -> Line<'static> {
    let mut name = e.name.clone();
    if e.is_dir() {
        name.push('/');
    }
    if e.link {
        name.push_str(" →");
    }
    if e.dataless {
        name.push_str(" ☁");
    }
    let field = field.map(|f| format!("  {f:>16}")).unwrap_or_default();
    let name = truncate(&name, width.saturating_sub(field.width()));
    let pad = width.saturating_sub(name.width() + field.width());
    let mut style = match (e.kind, e.link) {
        (Kind::Dir, _) => Style::new().fg(DIR),
        (Kind::Other, true) => Style::new().fg(Color::Red),
        (_, true) => Style::new().fg(LINK),
        _ => Style::new(),
    };
    if picked {
        style = style.fg(SELECTED).add_modifier(Modifier::BOLD);
    }
    if selected {
        style = style.add_modifier(Modifier::REVERSED);
    }
    Line::from(Span::styled(format!("{name}{}{field}", " ".repeat(pad)), style))
}

fn truncate(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    for c in s.chars() {
        if out.width() + 2 > w {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

fn truncate_left(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut tail: Vec<char> = Vec::new();
    for c in s.chars().rev() {
        if tail.iter().collect::<String>().width() + 2 > w {
            break;
        }
        tail.push(c);
    }
    std::iter::once('…').chain(tail.into_iter().rev()).collect()
}

/// The status line: where you are, the count, the filter and a message. Returns the cursor's
/// position while the filter is typed.
fn draw_status(f: &mut Frame, app: &App, area: Rect, theme: &Theme) -> Option<Position> {
    let mut spans = vec![Span::from(tilde(&app.cwd)).bold()];
    if let Some(Listing::Ready(v)) = app.listing(&app.cwd) {
        spans.push(Span::from(format!("  {} items", v.len())).fg(DIM));
    }
    let mut cursor = None;
    if app.filtering || !app.filter.is_empty() {
        spans.push(Span::from("  /"));
        let w = spans.iter().map(|s| s.content.width()).sum::<usize>() + app.filter.before().width();
        spans.push(Span::from(app.filter.as_str().to_string()).bold());
        if app.filtering {
            cursor = Some(Position::new(area.x + w.min(area.width as usize) as u16, area.y));
        }
    }
    if !app.selection.is_empty() {
        spans.push(Span::from(format!("  {} selected", app.selection.len())).fg(SELECTED));
    }
    if let Some(c) = app.clipboard_status() {
        spans.push(Span::from(format!("  {c}")).fg(SELECTED));
    }
    let mut jobs = app.jobs.running();
    if let Some(j) = jobs.next() {
        let more = jobs.count();
        let more = if more > 0 { format!(" (+{more} more)") } else { String::new() };
        let now = if j.progress.is_empty() { "starting" } else { &j.progress };
        spans.push(Span::from(format!("  {}: {now}{more}", j.label)).fg(LINK));
    }
    if app.status.text().is_some() {
        spans.push(Span::from("  "));
        spans.extend(app.status.line(theme).spans);
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
    cursor
}

/// `T`: the running jobs, the cursor's row in the selected style.
fn draw_jobs(f: &mut Frame, app: &App, l: &mut List, area: Rect, theme: &Theme) -> Option<Position> {
    let rows: Vec<String> = app
        .jobs
        .running()
        .map(|j| if j.progress.is_empty() { j.label.clone() } else { format!("{}: {}", j.label, j.progress) })
        .map(|t| format!(" {t}"))
        .collect();
    let w = rows.iter().map(|r| r.width() + 3).max().unwrap_or(20).max(36) as u16;
    let inner = frame(f, popup(area, w, rows.len().max(1) as u16 + 2), "Jobs (Enter cancels, Esc closes)", theme);
    if rows.is_empty() {
        f.render_widget(Paragraph::new(" No jobs running"), inner);
        return None;
    }
    l.set_len(rows.len());
    let top = l.window(inner.height as usize).start;
    list::draw(f, inner, l, &rows, theme);
    l.selected().map(|s| Position::new(inner.x, inner.y + (s - top) as u16))
}

/// The settings page: favorites `1`–`9`, each dimmed and marked when its folder is missing.
fn draw_settings(f: &mut Frame, app: &App, v: &SettingsView, area: Rect, theme: &Theme) -> Option<Position> {
    let title = format!("Settings · {}", tilde(&app.settings_path));
    let inner = frame(f, popup(area, 90, settings::FAVORITES as u16 + 5), &title, theme);
    let mut lines = vec![Line::from(" Favorites").bold()];
    let mut cursor = None;
    for n in 1..=settings::FAVORITES {
        let sel = v.sel() + 1 == n;
        // A long path keeps its end, the folder's own name; one being edited scrolls to its cursor.
        let lead = format!(" {n}  ");
        let room = (inner.width as usize).saturating_sub(lead.width() + 1);
        let (text, style, at) = match (&v.editing, sel) {
            (Some(buf), true) => {
                let view = buf.view(room);
                let mut spans = vec![Span::raw(lead.clone())];
                spans.extend(tui_story::draw::field_spans(&view, Style::new(), theme));
                cursor = Some(Position::new(
                    inner.x + (lead.width() + view.cursor).min(inner.width as usize) as u16,
                    inner.y + lines.len() as u16,
                ));
                lines.push(Line::from(spans));
                continue;
            }
            _ => {
                let (mark, value, style) = match app.settings.favorite(n) {
                    "" => ("", "(none)", Style::new().fg(DIM)),
                    fav if settings::resolve(app.fs.as_ref(), fav).is_none() => {
                        ("missing  ", fav, Style::new().fg(DIM))
                    }
                    fav => ("", fav, Style::new()),
                };
                let value = truncate_left(value, room.saturating_sub(mark.width()));
                (format!("{lead}{mark}{value}"), style, 0)
            }
        };
        if sel {
            cursor = Some(Position::new(inner.x + at.min(inner.width as usize) as u16, inner.y + lines.len() as u16));
        }
        let style = if sel && v.editing.is_none() { style.patch(theme.selected) } else { style };
        lines.push(Line::from(Span::styled(text, style)));
    }
    lines.push(Line::from(""));
    let help = if v.editing.is_some() {
        " Enter saves · Esc cancels · Ctrl-U clears"
    } else {
        " Enter edits · Esc closes · saved at once"
    };
    lines.push(Line::from(help).fg(DIM));
    f.render_widget(Paragraph::new(lines), inner);
    cursor
}

/// The find: the query on top, then results (or searching, no matches, an error).
fn draw_find(f: &mut Frame, v: &mut find::FindView, area: Rect, theme: &Theme) -> Option<Position> {
    let title = match v.mode {
        find::Mode::Spotlight => "Find by name · Spotlight".to_string(),
        find::Mode::Walk => format!("Find by name · walking {}", tilde(&v.root)),
        find::Mode::Contents => format!("Search contents · {}", tilde(&v.root)),
    };
    let r = popup(area, area.width.saturating_sub(8).max(40), area.height.saturating_sub(4));
    let inner = frame(f, r, &title, theme);
    let iw = inner.width as usize;
    let query = v.query.view(iw.saturating_sub(3));
    let mut lines = vec![Line::from(format!(" > {}", query.text)).bold()];
    let rows = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
    let mut at = None;
    match &v.results {
        _ if v.searching => lines.push(Line::from(" searching…").fg(DIM)),
        None if v.is_path() => lines.push(Line::from(" Enter goes there").fg(DIM)),
        None => lines.push(Line::from(" Enter searches · a / or ~ path jumps there").fg(DIM)),
        Some(Err(e)) => lines.push(Line::from(format!(" {e}")).fg(WARN)),
        Some(Ok(found)) if found.is_empty() => {
            let more = if v.mode == find::Mode::Spotlight { " · f walks this folder's tree" } else { "" };
            lines.push(Line::from(format!(" No matches{more}")).fg(DIM));
        }
        Some(Ok(found)) => {
            let cut = if found.len() >= find::MAX { format!(" (first {})", find::MAX) } else { String::new() };
            lines.push(Line::from(format!(" {} found{cut}", found.len())).fg(DIM));
            // A long result keeps its end, the item's own name.
            let labels: Vec<String> = found
                .iter()
                .map(|x| format!(" {}", truncate_left(&find::label(x, &v.root), iw.saturating_sub(1))))
                .collect();
            v.list.set_len(labels.len());
            let window = v.list.window(rows.height as usize);
            if v.editing {
                let shown: Vec<Line> = labels[window].iter().map(|l| Line::from(l.clone())).collect();
                f.render_widget(Paragraph::new(shown), rows);
            } else {
                list::draw(f, rows, &mut v.list, &labels, theme);
                at = v.list.selected().map(|s| Position::new(rows.x, rows.y + (s - window.start) as u16));
            }
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
    if v.editing { Some(Position::new(inner.x + (3 + query.cursor).min(iw) as u16, inner.y)) } else { at }
}
