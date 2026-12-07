# Keymap

`files` follows the shared keymap contract, ADR `2026-12-04_terminal-keymap-contract`
(`the author's ADR folder`): principles, universal keys, and the letters reserved for apps. The keys themselves live in
`src/actions.rs` (`ACTIONS`); the Enter menu (`ITEM_MENU`) and the key bar (`App::hints`) are in `src/menu.rs`.
This file holds only `files`'s own choices.

## App layer

| Key | Verb | Why this key |
|---|---|---|
| `e` | edit in `$EDITOR` | `atlas`'s edit key |
| `H` / `L` | back / forward through visited folders | Vim's shifted `h`/`l`, as in yazi and ranger |
| `1`–`9` | favorites | digits are app-layer |
| `T` | jobs (running copies and moves) | `frameio`'s transfers key |

## Menu only

Open with… and Quick Look have no key: Finder's Quick Look key, `space`, is selection here. New file has none
either: `n` is the contract's new folder.
