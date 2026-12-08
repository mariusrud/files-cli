//! The terminal loop: draw, wait briefly for a key, take finished listings and changes the watch
//! saw, repeat. The kitty
//! keyboard protocol is asked for where the terminal has it, so keys arrive unambiguous. `e`
//! suspends the loop: the terminal is handed to `$EDITOR`, then taken back.

use std::io::stdout;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::supports_keyboard_enhancement;

use crate::app::App;
use crate::ui;

pub fn run(app: &mut App) -> Result<()> {
    let mut terminal = ratatui::init();
    let enhanced = supports_keyboard_enhancement().unwrap_or(false);
    let enhance = || {
        if enhanced {
            let _ =
                execute!(stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
        }
    };
    let unenhance = || {
        if enhanced {
            let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
        }
    };
    enhance();
    let result = (|| -> Result<()> {
        while !app.quit {
            terminal.draw(|f| ui::draw(f, app))?;
            if event::poll(Duration::from_millis(50))?
                && let Event::Key(k) = event::read()?
                && k.kind != KeyEventKind::Release
            {
                app.handle_key(k);
            }
            if let Some(path) = app.take_edit() {
                unenhance();
                ratatui::restore();
                let said = edit(&path);
                terminal = ratatui::init();
                enhance();
                terminal.clear()?;
                app.edited(&path);
                if let Err(e) = said {
                    app.message = Some(format!("$EDITOR: {e:#}"));
                }
            }
            app.poll();
        }
        Ok(())
    })();
    unenhance();
    ratatui::restore();
    result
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
