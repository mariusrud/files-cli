//! Drawing: three columns (parent | current | preview), the status line, the key bar and the
//! overlays. Terminal-native, as `atlas` is: the 16 ANSI colours only, no painted background, no
//! Nerd Font icons, and the real terminal cursor on the highlighted row.
//!
//! Below 100 columns the parent column hides; below 60 the preview hides too.

use std::path::Path;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use crate::actions;
use crate::app::{App, Listing, Overlay};
use crate::find;
use crate::fs::{Cloud, Entry, Kind, ListError};
use crate::listing;
use crate::menu::{self, MenuView};
use crate::ops::{self, ConfirmView, ConflictView, PromptView};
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
    let bar = u16::from(app.state.show_keys);
    let [main, status, keys] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(bar)]).areas(area);
    app.rows = main.height as usize;
    let cursor = draw_columns(f, app, main);
    let cursor = draw_status(f, app, status).or(cursor);
    if bar == 1 {
        draw_keys(f, app, keys);
    }
    let cursor = match &app.overlay {
        Some(Overlay::Menu(m)) => draw_menu(f, m, area),
        Some(Overlay::Help { scroll }) => draw_help(f, *scroll, area),
        Some(Overlay::Jobs { sel }) => draw_jobs(f, app, *sel, area),
        Some(Overlay::Settings(v)) => draw_settings(f, app, v, area),
        Some(Overlay::Find(v)) => draw_find(f, v, area),
        Some(Overlay::Confirm(v)) => draw_confirm(f, v, area),
        Some(Overlay::Prompt(v)) => draw_prompt(f, v, area),
        Some(Overlay::Conflict(v)) => draw_conflict(f, v, area),
        None => cursor,
    };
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
        f.render_widget(Paragraph::new(text).wrap(ratatui::widgets::Wrap { trim: true }), inner);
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
    f.render_widget(Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }), area);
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
fn draw_status(f: &mut Frame, app: &App, area: Rect) -> Option<Position> {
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
    if let Some(m) = &app.message {
        spans.push(Span::from(format!("  {m}")));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
    cursor
}

fn draw_keys(f: &mut Frame, app: &App, area: Rect) {
    let mut spans = Vec::new();
    for (k, what) in app.hints() {
        spans.push(Span::from(k).bold());
        spans.push(Span::from(format!(" {what}   ")).fg(DIM));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn popup(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h }
}

fn draw_menu(f: &mut Frame, m: &MenuView, area: Rect) -> Option<Position> {
    let rows: Vec<(String, String)> = m
        .rows
        .iter()
        .map(|a| {
            let key = actions::def_of(*a).keys.first().map(actions::key_label).unwrap_or_default();
            (menu::label(*a).to_string(), key)
        })
        .collect();
    let w = rows.iter().map(|(l, k)| l.width() + k.width() + 6).max().unwrap_or(10).max(m.title.width() + 4) as u16;
    let r = popup(area, w.max(24), rows.len() as u16 + 2);
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(format!(" {} ", m.title));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let iw = inner.width as usize;
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(i, (l, k))| {
            let pad = iw.saturating_sub(l.width() + k.width() + 2);
            let text = format!(" {l}{}{k} ", " ".repeat(pad));
            let style = if i == m.sel { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
            Line::from(Span::styled(text, style))
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    Some(Position::new(inner.x, inner.y + m.sel as u16))
}

fn draw_jobs(f: &mut Frame, app: &App, sel: usize, area: Rect) -> Option<Position> {
    let rows: Vec<String> = app
        .jobs
        .running()
        .map(|j| if j.progress.is_empty() { j.label.clone() } else { format!("{}: {}", j.label, j.progress) })
        .collect();
    let empty = rows.is_empty();
    let rows = if empty { vec!["No jobs running".to_string()] } else { rows };
    let w = rows.iter().map(|r| r.width() + 4).max().unwrap_or(20).max(36) as u16;
    let r = popup(area, w, rows.len() as u16 + 2);
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(" Jobs (Enter cancels, Esc closes) ");
    let inner = block.inner(r);
    f.render_widget(block, r);
    let sel = sel.min(rows.len() - 1);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let style = if i == sel && !empty { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
            Line::from(Span::styled(format!(" {t:<width$}", width = inner.width.saturating_sub(1) as usize), style))
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
    (!empty).then(|| Position::new(inner.x, inner.y + sel as u16))
}

fn draw_help(f: &mut Frame, scroll: usize, area: Rect) -> Option<Position> {
    let lines = actions::help_lines();
    let r = popup(area, 80, area.height.saturating_sub(2));
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(" Keys (? or Esc closes) ");
    let inner = block.inner(r);
    f.render_widget(block, r);
    let text: Vec<Line> = lines.into_iter().skip(scroll).map(Line::from).collect();
    f.render_widget(Paragraph::new(text), inner);
    None
}

/// The settings page: favorites `1`–`9`, each dimmed and marked when its folder is missing.
fn draw_settings(f: &mut Frame, app: &App, v: &SettingsView, area: Rect) -> Option<Position> {
    let r = popup(area, 90, settings::FAVORITES as u16 + 5);
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(format!(" Settings · {} ", tilde(&app.settings_path)));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let mut lines = vec![Line::from(" Favorites").bold()];
    let mut cursor = None;
    for n in 1..=settings::FAVORITES {
        let sel = v.sel + 1 == n;
        // A long path keeps its end, the folder's own name; one being edited scrolls to its cursor.
        let lead = format!(" {n}  ");
        let room = (inner.width as usize).saturating_sub(lead.width() + 1);
        let (text, style, at) = match (&v.editing, sel) {
            (Some(buf), true) => {
                let (shown, col) = buf.view(room);
                (format!("{lead}{shown}"), Style::new(), lead.width() + col)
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
        let style = if sel && v.editing.is_none() { style.add_modifier(Modifier::REVERSED) } else { style };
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
fn draw_find(f: &mut Frame, v: &find::FindView, area: Rect) -> Option<Position> {
    let r = popup(area, area.width.saturating_sub(8).max(40), area.height.saturating_sub(4));
    f.render_widget(Clear, r);
    let title = match v.mode {
        find::Mode::Spotlight => " Find by name · Spotlight ".to_string(),
        find::Mode::Walk => format!(" Find by name · walking {} ", tilde(&v.root)),
        find::Mode::Contents => format!(" Search contents · {} ", tilde(&v.root)),
    };
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(r);
    f.render_widget(block, r);
    let iw = inner.width as usize;
    let (query, col) = v.query.view(iw.saturating_sub(3));
    let mut lines = vec![Line::from(format!(" > {query}")).bold()];
    let room = (inner.height as usize).saturating_sub(2);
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
            let off = (v.sel + 1).saturating_sub(room);
            for (i, x) in found.iter().enumerate().skip(off).take(room) {
                let text = truncate(&format!(" {}", find::label(x, &v.root)), iw);
                let style =
                    if i == v.sel && !v.editing { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
                lines.push(Line::from(Span::styled(
                    format!("{text}{}", " ".repeat(iw.saturating_sub(text.width()))),
                    style,
                )));
            }
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
    if v.editing {
        Some(Position::new(inner.x + (3 + col).min(iw) as u16, inner.y))
    } else {
        let off = (v.sel + 1).saturating_sub(room);
        Some(Position::new(inner.x, inner.y + 2 + (v.sel - off) as u16))
    }
}

/// A row of buttons, the highlighted one reversed. Returns the line and the highlighted button's
/// column.
fn buttons(labels: &[&str], sel: usize) -> (Line<'static>, u16) {
    let mut spans = vec![Span::from(" ")];
    let mut x = 1;
    let mut at = 0;
    for (i, l) in labels.iter().enumerate() {
        let text = format!("[ {l} ]");
        if i == sel {
            at = x;
            spans.push(Span::styled(text.clone(), Style::new().add_modifier(Modifier::REVERSED)));
        } else {
            spans.push(Span::from(text.clone()));
        }
        spans.push(Span::from("  "));
        x += text.width() + 2;
    }
    (Line::from(spans), at as u16)
}

/// A small dialog: a title, lines of text, then the buttons. The cursor sits on the highlighted
/// button.
fn dialog(f: &mut Frame, area: Rect, title: &str, text: Vec<Line<'static>>, labels: &[&str], sel: usize) -> Position {
    let (row, at) = buttons(labels, sel);
    let w = text.iter().map(Line::width).chain([row.width(), title.width() + 4]).max().unwrap_or(20) + 4;
    let r = popup(area, w.max(36) as u16, text.len() as u16 + 4);
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(format!(" {title} "));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let y = inner.y + text.len() as u16 + 1;
    let mut lines = text;
    lines.push(Line::from(""));
    lines.push(row);
    f.render_widget(Paragraph::new(lines), inner);
    Position::new(inner.x + at, y)
}

fn draw_confirm(f: &mut Frame, v: &ConfirmView, area: Rect) -> Option<Position> {
    let text = vec![Line::from(format!(" {}", v.question())), dim(" Finder's Put Back can restore it.")];
    Some(dialog(f, area, "Trash", text, &["Cancel", "Move to Trash"], usize::from(v.trash)))
}

fn draw_conflict(f: &mut Frame, v: &ConflictView, area: Rect) -> Option<Position> {
    let name = v.q.taken.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = v.q.taken.parent().map(tilde).unwrap_or_default();
    let mark = if v.to_all { "[x]" } else { "[ ]" };
    let text = vec![
        Line::from(format!(" {name} is already in {dir}.")),
        Line::from(format!(" {mark} Apply to all (a)")).fg(DIM),
    ];
    let labels: Vec<&str> = ops::CHOICES.iter().map(|(_, l)| *l).collect();
    Some(dialog(f, area, "Name taken", text, &labels, v.sel))
}

fn draw_prompt(f: &mut Frame, v: &PromptView, area: Rect) -> Option<Position> {
    let r = popup(area, 60, 3);
    f.render_widget(Clear, r);
    let block = Block::default().borders(Borders::ALL).title(format!(" {} ", v.title));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let (shown, col) = v.text.view(inner.width.saturating_sub(1) as usize);
    f.render_widget(Paragraph::new(Line::from(format!(" {shown}"))), inner);
    Some(Position::new(inner.x + (1 + col).min(inner.width as usize) as u16, inner.y))
}
