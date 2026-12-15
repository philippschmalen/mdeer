<p align="center"><img src="assets/logo.svg" width="128" alt="MDeer logo: a deer whose antlers form the letter M"></p>

# MDeer

A lightweight markdown reader and editor, like Notepad but for markdown. Written in Rust, styled with JetBrains Mono and Tokyo Night, starts in well under a second. Runs natively on Ubuntu and Windows 11.

- Bare `mdeer` opens straight into a focused scratchpad (silently persisted across closes, zero save popups)
- Existing `.md` files open rendered (reading view); `Ctrl+E` switches to a syntax-highlighted source view
- Autosaves as you type; no projects, workspaces, menus, or statusline; real files are not remembered across runs
- One window, files and scratchpads as tabs; opening or dropping another file adds a tab to the running window
- Local images, relative links between notes, clickable task checkboxes

## Quickstart

**Windows 11:**

```powershell
winget install PhilippSchmalen.MDeer
mdeer --register
```

`--register` adds MDeer to Explorer's **Open with** for `.md` files (making it the default if no other app is set) and adds a per-user Start Menu shortcut so you can launch MDeer from Start or pin it to the taskbar like Notepad. No admin rights are needed. The exe is unsigned, so Windows may warn about or block a new release until it builds a reputation. On a work machine, ask your IT department to allow it, or use the WSL2 route below.

**Ubuntu 24.04+:**

```sh
curl -fsSL https://raw.githubusercontent.com/philippschmalen/mdeer/main/install.sh | sh
```

This installs `mdeer` to `~/.local/bin` and makes it the default app for markdown. No sudo is needed. Then run `mdeer notes.md`.

**WSL2 (the older Windows route):** run the same installer inside an Ubuntu 24.04+ WSL2 distro. It also adds MDeer to Explorer's **Open with** menu for `.md` files. To make it the default, right-click a `.md` file → **Open with** → **Choose another app** → **MDeer** → **Always**. Files on `C:\` and inside WSL (`\\wsl.localhost\...`) both work. MDeer runs inside WSL and shows its window through WSLg.

## Usage

```sh
mdeer                 # open a markdown scratchpad (restores persisted scratchpads)
mdeer notes.md        # open a file (or start a new file created lazily on first edit)
mdeer a.md b.md       # open several as tabs
mdeer .               # open every .md in a directory as tabs
mdeer --register      # register .md file association and app launcher / Start Menu shortcut
mdeer --unregister    # undo --register
mdeer --version       # print the version
```

| Shortcut | Action |
|---|---|
| `Ctrl+P` | Command palette: every command and its shortcut |
| `Ctrl+N` | New scratchpad tab |
| `Ctrl+O` | Open file in a new tab (or drag and drop files onto the window) |
| `Ctrl+S` | Save (promotes a scratchpad to a `.md` file; flushes a backed file) |
| `Ctrl+Shift+S` | Save as… |
| `Ctrl+W` | Close tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous tab |
| `Ctrl+E` | Toggle reading / source view |
| `Ctrl+B` / `Ctrl+I` / `Ctrl+K` | Bold / italic / link (source view) |
| `Enter` / `Shift+Enter` | Continue list or quote (Enter on an empty item ends it) / plain newline |
| `Tab` / `Shift+Tab` | Indent / outdent list item |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset |

### Tables

In source view, the cursor in a table changes what keys do. Only the table you work on is reformatted (pipes aligned, missing cells filled); every action is one `Ctrl+Z`.

| Shortcut | Action |
|---|---|
| `Ctrl+P` → **Insert table…** | Insert an empty table; type a size like `4x3` (columns x rows) |
| `Tab` / `Shift+Tab` | Next / previous cell (`Tab` on the last cell adds a row) |
| `Enter` | Same column, next row (adds one at the end; on an empty last row, leaves the table) |
| `Alt+Shift+↓` / `↑` | Insert row below / above |
| `Alt+Shift+→` / `←` | Insert column right / left |
| `Alt+↑` / `↓` / `←` / `→` | Move row / column |
| `Ctrl+Shift+Backspace` / `Ctrl+Shift+Delete` | Delete row / column |

Alignment comes from the colons in the separator row (`:--`, `:-:`, `--:`). Pasting cells copied from a spreadsheet inserts them as a table; `Ctrl+Z` right after turns it back into the pasted text.

In source view, `(` `[` `{` `"` and backticks auto-close, and typing over a selection with these or `*` `_` `~` `=` wraps the selection. Typing three backticks at the start of a line adds the closing fence.

### Scratchpads, external changes and closing

Launching `mdeer` without arguments opens an untitled scratchpad in Source view (deriving its tab title from the first non-empty line, or `Untitled` when empty). Non-empty scratchpads autosave silently in MDeer's per-user data directory (`~/.local/share/mdeer/scratch` on Linux, `%LOCALAPPDATA%\mdeer\scratch` on Windows), so closing the window never prompts and reopening `mdeer` brings them back. Opening a specific file (`mdeer notes.md`) opens only that file without loading scratchpads. Explicitly closing a non-empty scratchpad tab (`Ctrl+W`, `×`, or middle-click) shows a non-modal inline banner to **Save…**, **Discard**, or **Cancel** (`Esc`); empty scratchpads close silently.

When an external change is detected, MDeer reloads an unedited file or merges it with your unsaved edits. Non-overlapping changes combine automatically. Overlapping changes become labelled Git-style conflict markers, autosaved into the `.md` file without extra backup copies.

Conflicted files show Source view, including when reopened. Resolve each region with **Keep mine**, **Use disk**, or **Keep both**, or edit the markers manually. Keep both retains both alternatives and removes that region's markers. Further merging pauses if you have unsaved unresolved conflicts and the disk file changes again.

Successfully saved markers do not prevent closing. If saving fails, the note stays open; a failed Window close keeps all Tabs open. Retry, cancel closing, or explicitly confirm discarding unsaved edits. This is not crash recovery and cannot prevent another editor from subsequently overwriting the file.

To uninstall: `mdeer --unregister`, then `rm ~/.local/bin/mdeer` on Linux or `winget uninstall PhilippSchmalen.MDeer` on Windows.

## Build from source

```sh
cargo install mdeer
```

## Development

- Issues are tracked with [beads](https://github.com/gastownhall/beads): `bd ready`
- Git hooks (`.beads/hooks`) run `cargo fmt --check` and clippy on commit, and `cargo test` on push. Commit messages must follow Conventional Commits.
- Perf smoke check (1 MB document): `cargo test --release -- --ignored --nocapture perf`
- Design decisions live in [`docs/adr/`](docs/adr/), terms in [`GLOSSARY.md`](GLOSSARY.md)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option. Bundled third-party code, fonts and themes are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in MDeer by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

MDeer has no telemetry and makes no network requests.

Notepad is a trademark of Microsoft Corporation; Obsidian is a trademark of Dynalist Inc. MDeer is not affiliated with either.
