//! The terminal loop: draw, wait briefly for a key or a paste, take finished listings and changes
//! the watch saw, repeat. The terminal is `tui-story`'s guard: kitty keys where the terminal has
//! them, bracketed paste, the bar cursor while a field has focus, and everything restored on quit
//! or a crash. `e` suspends the loop: the guard hands the terminal to `$EDITOR`, then takes it back.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::Result;
use tui_story::Guard;
use tui_story::ratatui::crossterm::event::{self, Event, KeyEventKind};

use crate::app::App;
use crate::ui;

pub fn run(app: &mut App) -> Result<()> {
    let (guard, mut terminal) = Guard::enter()?;
    while !app.quit {
        guard.typing(app.typing())?;
        terminal.draw(|f| ui::draw(f, app))?;
        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => app.handle_key(k),
                Event::Paste(text) => app.handle_paste(&text),
                _ => {}
            }
        }
        if let Some(path) = app.take_edit() {
            let said = guard.suspend(|| edit(&path))?;
            terminal.clear()?;
            app.edited(&path);
            if let Err(e) = said {
                app.status.error(format!("$EDITOR: {e:#}"));
            }
        }
        app.poll();
    }
    Ok(())
}

/// Runs `$EDITOR` (else `vi`) on the file through the shell, so an `$EDITOR` with arguments
/// works, and waits for it.
fn edit(path: &Path) -> Result<()> {
    let editor = std::env::var("EDITOR").ok().filter(|e| !e.trim().is_empty()).unwrap_or_else(|| "vi".into());
    let status = Command::new("/bin/sh").arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(path).status()?;
    if !status.success() {
        anyhow::bail!("{editor} exited with {status}");
    }
    Ok(())
}
