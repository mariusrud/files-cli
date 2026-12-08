# files

A Finder for the terminal: a three-column browser of the local Mac disk, keyed by the shared keymap contract.
Settled design: `.scratch/files-cli/spec.md`; tickets alongside it in `issues/`. Why Rust:
`docs/adr/2026-12-07_rust-ratatui.md`.

```bash
cargo build --release && install -m 755 target/release/files ~/.local/bin/files
```

On another Mac (macOS only; needs Rust, ripgrep for find, and read access to the private `files-cli` and
`tui-story` repos):

```bash
CARGO_NET_GIT_FETCH_WITH_CLI=true cargo install --git https://github.com/mariusrud/files-cli
```

`fs` (zsh, `shell/fs.zsh`, sourced from `~/.zshrc`) runs `files` and leaves the shell in the last folder visited.

## Where things live

- `src/fs.rs`: `Fs`, the one seam between the app and the Mac (disk, open, reveal, the FSEvents watch…), and
  `LocalFs`.
- `src/actions.rs`: `ACTIONS`, the single table behind key bindings, help, the menu's labels and the key bar's
  keys. `src/menu.rs`: the Enter menu and the key bar (`App::hints`).
- `src/jobs.rs`: `Jobs`, background copies, moves and trashing, reached only through its channels; every name
  clash goes through `Worker::on_conflict` to the app's conflict dialog. `src/selection.rs`: the selection, by path.
- `src/ops.rs`: rename, new folder and file, `D` and `e`, and the dialogs (name prompt, Trash confirm, conflict).
  `src/clipboard.rs`: the app's clipboard, paste and `C`.
- `src/app.rs` (state, keys, listing off the UI thread), `src/ui.rs` (drawing), `src/tui.rs` (terminal loop).
- `src/listing.rs`: what a listing shows: natural order, the sorts `t` cycles and their field, hidden files, the
  `/` filter's match and keys.
- `src/preview.rs`: a file's preview (coloured first lines, or kind and size); `ui.rs::draw_info` is `i`.
- `src/find.rs`: `f` (Spotlight, then a walk of the tree), the typed-path jump, `F` (ripgrep); its overlay's keys.
- `src/state.rs`: runtime state (last folder, sort, hidden, key bar), kept where `State::path` says.
  `src/settings.rs`: the settings page's choices (favorites) and its keys, kept where `Settings::path` says.
- `src/main.rs`: the command line (`files [path]`, `--cwd-file` for `fs`).

## Invariants

- Listing never runs on the UI thread: `App::request`; `tests/tui.rs::a_slow_folder_shows_loading_and_keys_still_move`.
  Sizes and dates are read only when the sort shows them (`Sort::needs_stat`); a key that changes the sort,
  hidden files or the filter re-applies them to listings already read (`App::reshow`).
- Visible folders follow the disk: the watch covers the parent, current and previewed folders, re-aimed as you
  move (`App::retarget`); a change lists its folder again and drops cached looks and sizes (`App::changed`,
  `App::now_watching`); `tests/refresh.rs`.
- Copies and moves never run on the UI thread, and never leave a partial item under its real name: a temp name
  renamed into place, swept on the next start if a run dies; `tests/jobs.rs`.
- Tests drive the app with keys on a scratch folder and read the screen; the Mac-only parts of `Fs` are fakes
  that record, so tests never open apps (`tests/common/mod.rs`).
- Nothing is deleted permanently: the user's items go to the Trash, with Put Back
  (`docs/adr/2026-12-07_trash-through-the-system-call.md`; `tests/smoke.rs`). A Replace trashes the old item only
  once the new one is complete (`tests/jobs.rs::a_replace_trashes_the_old_item_only_once_the_new_one_is_complete`).
- Cloud placeholders are never read, nor online-only folders listed:
  `docs/adr/2026-12-07_cloud-placeholders-never-read.md`; `tests/preview.rs::a_cloud_placeholder_is_never_read`,
  `::a_cloud_only_folder_is_never_listed`. Content search refuses to run without the I/O guard
  (`find::rg`; `tests/grep_guard.rs`).
- Terminal-native: 16 ANSI colours, no painted background, no Nerd Font icons, the real cursor on the
  highlighted row (`ui.rs` header).

## Keys

`docs/keymap.md` (the app layer); every key is in `src/actions.rs`.
