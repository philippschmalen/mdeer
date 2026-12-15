# ADR-0009: Notepad-like untitled scratchpads, lazy Reading cache, and JetBrains Mono

**Date**: 2026-12-15
**Status**: accepted
**Deciders**: project maintainer

## Context

Previously, bare `mdeer` scanned the current working directory and exited with an error if no `.md` files existed, and `mdeer <new.md>` failed when the file did not yet exist. That made launching MDeer from a desktop launcher, Start Menu, or terminal as a quick markdown scratchpad/clipboard impossible. Meanwhile, every opened `Doc` eagerly constructed its own `CommonMarkCache` (deserializing `syntect`'s default syntax and theme sets), adding cold-start overhead even when opening directly into Source view.

## Decision

1. **Bare launch & explicit directories**: Bare `mdeer` opens directly into a focused Source-view **Scratchpad** (restoring persisted scratchpads if any exist, else creating a fresh blank one). Opening every `.md` file in a folder moves to an explicit directory argument (`mdeer .` / `mdeer <dir>`), which errors if the directory has no markdown files. Passing a non-existent file (`mdeer todo.md`) opens a lazy new-file buffer in Source view (failing if the parent directory does not exist) and creates the file only on first edit or `Ctrl+S`.
2. **Windows 11 Notepad-style scratchpad persistence**: Non-empty scratchpads autosave silently into a per-user scratch directory (`$XDG_DATA_HOME/mdeer/scratch` on Linux, `%LOCALAPPDATA%\mdeer\scratch` on Windows). Window close never prompts and preserves all non-empty scratchpads; cold-launching `mdeer <file>` opens only the requested file(s) without loading scratchpads, keeping real files unremembered. Only explicitly closing a non-empty scratchpad tab (`Ctrl+W` / `×` / middle-click) — a destructive delete — asks via a non-modal inline `Save… / Discard / Cancel` banner.
3. **Minimal affordances**: Add `Ctrl+N` (new scratchpad), `Ctrl+S` (promote scratchpad via Save dialog or flush file save), `Ctrl+Shift+S` (Save As…), a minimal `+` button once 2+ tabs are open, and drag-and-drop file opening. No menus, toolbars, or statusline.
4. **Windows Start Menu shortcut**: `mdeer --register` on Windows creates a per-user Start Menu `.lnk` shortcut via native COM (`lnks`, keeping `#![forbid(unsafe_code)]`), removed by `--unregister`.
5. **Lazy shared Reading cache**: Move `CommonMarkCache` from each `Doc` to a single `Option<CommonMarkCache>` on `App`, initialized only when Reading view is first rendered.
6. **JetBrains Mono + Tokyo Night**: Bundle unmodified `JetBrainsMono-Regular.ttf` (v2.304, SIL OFL 1.1, with `assets/JetBrainsMono-OFL.txt` and `THIRD_PARTY_LICENSES.md` attribution) as the primary font across Source view, Reading view, and UI alongside Tokyo Night, removing unused `Hack` and `Ubuntu-Light` from runtime `FontDefinitions` while keeping emoji fallbacks.

## Alternatives Considered

### Classic Notepad modal save prompt on close
- **Pros**: No state stored on disk for scratchpads.
- **Cons**: Interrupts closing the window with a dialog even for quick throwaway notes, contradicting MDeer's zero-nag autosave ethos.

### Purely ephemeral in-memory scratchpads
- **Pros**: Zero storage management.
- **Cons**: Accidental window close or reboot silently destroys quick notes and ideas.

### Hand-crafted binary `.lnk` writer on Windows
- **Pros**: Zero extra crates.
- **Cons**: `.lnk` files without a Shell `LinkTargetIDList` can trigger Defender heuristics, risky for an already-unsigned binary (ADR-0005). Wrapping native `IShellLinkW` via `lnks` produces a standard Windows shortcut without `unsafe` in MDeer.

## Consequences

### Positive
- Launching `mdeer` from terminal, Start Menu, or desktop launcher lands in a live, focused markdown scratchpad with zero syntect startup cost.
- Zero popups on window close; destructive single-tab discard is still guarded cleanly inline.
- Cohesive JetBrains Mono + Tokyo Night visual identity across platforms.

### Negative
- Breaking CLI change: users expecting bare `mdeer` to open all `.md` files in the current directory must now run `mdeer .`.
- Binary grows by ~268 KB for the bundled JetBrains Mono TTF.
