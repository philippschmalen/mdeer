# Glossary

- **Reading view**: the default, rendered, read-only view of an existing non-empty file. Task checkboxes are clickable.
- **Source view**: the editable plain-text view with markdown syntax highlighting. Toggled with `Ctrl+E`; default for Scratchpads, empty or newly created files, and files with unresolved MDeer conflicts.
- **Scratchpad**: an untitled markdown tab not bound to a user file path. Autosaves silently in MDeer's per-user scratch directory across window closes, derives its title from its first non-empty line (`Untitled` when empty), and can be promoted to a real `.md` file with `Ctrl+S`.
- **Tab**: one open file or Scratchpad. The tab bar is only shown when more than one tab is open.
- **Window**: the single MDeer window owned by the primary instance (see ADR-0003).
- **Primary instance**: the first running `mdeer` process; later invocations forward their launch requests to it.
- **Autosave**: writing edits to disk ~500 ms after typing stops, on focus loss and on close.
- **External change**: a change to an open file made outside MDeer.
- **Merge**: combining local edits and external changes relative to their common earlier version.
- **Conflict**: overlapping local edits and external changes that cannot be merged automatically. A conflict can be saved but still need resolution.
- **Command palette**: the `Ctrl+P` list of every command with its shortcut, filtered as you type (see ADR-0007).
- **Table helper**: a Source view action that edits a GFM table as text — moving between cells, changing rows and columns, inserting or pasting a table — and realigns only that table (see ADR-0008).
