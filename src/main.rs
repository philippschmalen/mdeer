#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(unix)]
mod desktop;
mod doc;
mod instance;
mod palette;
#[cfg(windows)]
mod register;
mod scratch;
mod source;
mod table;
mod theme;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::Receiver;

use doc::{Doc, DocId};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, OutputCommand, ViewportCommand};
use egui_commonmark::CommonMarkCache;
use instance::Launch;
use palette::{Command, Outcome, Palette, Scope};

struct App {
    docs: Vec<Doc>,
    active: usize,
    title: String,
    /// Launches forwarded by later `mdeer` invocations.
    inbox: Option<Receiver<Launch>>,
    pending_close: Option<PendingClose>,
    /// Inline confirmation for closing a single non-empty scratchpad tab.
    pending_scratch_close: Option<DocId>,
    /// Shared Reading-view cache, initialized lazily on first Reading view render.
    markdown_cache: Option<CommonMarkCache>,
    /// Per-user scratchpad directory (temp dir in tests).
    scratch_dir: Option<PathBuf>,
    /// Last zoom factor written to `zoom_file()`.
    saved_zoom: f32,
    palette: Option<Palette>,
    /// Give the Source editor keyboard focus this frame.
    focus_editor: bool,
}

enum CloseTarget {
    Tab(DocId),
    Window,
}

struct PendingClose {
    target: CloseTarget,
    failed: Vec<DocId>,
    confirming: Option<DocId>,
    /// Approval applies only to this document's exact pending text.
    discarded: Vec<(DocId, String)>,
}

/// Whether `shortcut` was pressed this frame, without consuming it.
fn pressed(ui: &egui::Ui, shortcut: &KeyboardShortcut) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                if *key == shortcut.logical_key && modifiers.matches_logically(shortcut.modifiers))
        })
    })
}

const DEFAULT_ZOOM: f32 = 1.4;

/// The only setting MDeer remembers between runs.
fn zoom_file() -> Option<PathBuf> {
    // Tests drive `App::show`; they must never write the user's settings.
    if cfg!(test) {
        return None;
    }
    #[cfg(windows)]
    let dir = PathBuf::from(std::env::var_os("APPDATA")?);
    #[cfg(not(windows))]
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some(dir.join("mdeer").join("zoom"))
}

/// egui clamps zoom to 0.2..=5.0; anything else (or garbage) falls back to the default.
fn parse_zoom(s: &str) -> f32 {
    s.trim()
        .parse()
        .ok()
        .filter(|z| (0.2..=5.0).contains(z))
        .unwrap_or(DEFAULT_ZOOM)
}

fn load_zoom() -> f32 {
    parse_zoom(
        &zoom_file()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default(),
    )
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

/// Decodes `%XX` escapes (e.g. `My%20Note.md`); invalid escapes stay as-is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) if b[i] == b'%' => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A link without a URI scheme, resolved against `dir`: `(path, #anchor)`.
fn local_link(dir: &Path, url: &str) -> Option<(PathBuf, Option<String>)> {
    let scheme = url
        .find(':')
        .is_some_and(|c| !url[..c].contains(['/', '#']));
    if scheme || url.starts_with('#') {
        return None;
    }
    let (path, anchor) = match url.split_once('#') {
        Some((p, a)) => (p, Some(a.to_owned())),
        None => (url, None),
    };
    Some((dir.join(percent_decode(path)), anchor))
}

fn markdown_files_in_dir(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file() && is_markdown(p))
        .collect();
    files.sort_by_key(|p| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    });
    if files.is_empty() {
        return Err(format!("no .md files in {}", dir.display()));
    }
    Ok(files)
}

impl App {
    fn next_scratch_path(&self) -> PathBuf {
        let dir = self
            .scratch_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("mdeer-scratch"));
        scratch::next_path(&dir)
    }

    fn new_scratch_tab(&mut self) {
        let doc = Doc::new_scratch(self.next_scratch_path());
        self.docs.push(doc);
        self.active = self.docs.len() - 1;
        self.focus_editor = true;
    }

    /// Loads non-empty persisted scratchpads not already open in this window.
    fn restore_persisted_scratchpads(&mut self) -> Option<usize> {
        let dir = self.scratch_dir.as_ref()?;
        let mut first = None;
        for path in scratch::list_persisted(dir) {
            if self
                .docs
                .iter()
                .any(|d| d.scratch_storage() == Some(path.as_path()))
            {
                continue;
            }
            let Ok(doc) = Doc::open_scratch(path) else {
                continue;
            };
            if doc.is_empty_scratch() {
                doc.delete_scratch_file();
                continue;
            }
            let idx = self.docs.len();
            self.docs.push(doc);
            first.get_or_insert(idx);
        }
        first
    }

    /// Lands in a ready-to-type scratchpad: reuses an open scratchpad tab if present,
    /// otherwise restores persisted scratchpads or creates a fresh blank one.
    fn focus_or_open_scratchpad(&mut self) {
        if let Some(doc) = self.docs.get_mut(self.active)
            && doc.is_scratch()
        {
            doc.editing = true;
            self.focus_editor = true;
            return;
        }
        if let Some(idx) = self.docs.iter().position(Doc::is_scratch) {
            self.active = idx;
            self.docs[idx].editing = true;
            self.focus_editor = true;
            return;
        }
        if let Some(first) = self.restore_persisted_scratchpads() {
            self.active = first;
            self.docs[first].editing = true;
            self.focus_editor = true;
        } else {
            self.new_scratch_tab();
        }
    }

    /// Focus `path` if it is already open, else open it in a new tab.
    fn open(&mut self, path: &Path) -> std::io::Result<()> {
        let key = doc::file_key(path)?;
        let existing = self
            .docs
            .iter()
            .position(|d| d.path().and_then(|p| doc::file_key(p).ok()).as_ref() == Some(&key));
        self.active = match existing {
            Some(i) => i,
            None => {
                self.docs.push(Doc::open(path)?);
                self.docs.len() - 1
            }
        };
        self.focus_editor = self.docs[self.active].editing;
        Ok(())
    }

    fn report_error(&mut self, msg: String) {
        if let Some(doc) = self.docs.get_mut(self.active) {
            doc.error = Some(msg);
        } else {
            eprintln!("mdeer: {msg}");
        }
    }

    fn open_path_or_dir(&mut self, path: &Path) {
        if path.is_dir() {
            match markdown_files_in_dir(path) {
                Ok(files) => {
                    for file in files {
                        if let Err(e) = self.open(&file) {
                            self.report_error(format!("{}: {e}", file.display()));
                        }
                    }
                }
                Err(msg) => self.report_error(msg),
            }
        } else if let Err(e) = self.open(path) {
            self.report_error(format!("{}: {e}", path.display()));
        }
    }

    fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Markdown", &["md", "markdown"])
            .add_filter("All files", &["*"]);
        if let Some(dir) = self.docs.get(self.active).and_then(|d| d.path()?.parent()) {
            dialog = dialog.set_directory(dir);
        }
        for path in dialog.pick_files().unwrap_or_default() {
            if let Err(e) = self.open(&path) {
                self.report_error(format!("{}: {e}", path.display()));
            }
        }
    }

    fn save_doc_to(&mut self, idx: usize, dest: &Path) -> Result<(), String> {
        let dest_key = doc::file_key(dest).map_err(|e| format!("Could not save: {e}"))?;
        let duplicate = self.docs.iter().enumerate().any(|(j, d)| {
            j != idx && d.path().and_then(|p| doc::file_key(p).ok()).as_ref() == Some(&dest_key)
        });
        if duplicate {
            return Err("That file is already open in another tab.".to_owned());
        }
        self.docs[idx]
            .save_as(dest)
            .map_err(|e| format!("Could not save: {e}"))
    }

    fn save_dialog(&mut self, idx: usize) -> bool {
        let Some(doc) = self.docs.get(idx) else {
            return false;
        };
        let mut dialog = rfd::FileDialog::new()
            .add_filter("Markdown", &["md", "markdown"])
            .add_filter("All files", &["*"]);
        if let Some(path) = doc.path() {
            if let Some(dir) = path.parent() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                dialog = dialog.set_file_name(name);
            }
        } else {
            dialog = dialog.set_file_name(scratch::suggested_filename(&doc.text));
        }
        let Some(dest) = dialog.save_file() else {
            return false;
        };
        match self.save_doc_to(idx, &dest) {
            Ok(()) => true,
            Err(msg) => {
                self.docs[idx].error = Some(msg);
                false
            }
        }
    }

    fn remove_tab(&mut self, id: DocId, ctx: &egui::Context) {
        self.docs.retain(|doc| doc.doc_id() != id);
        if self.pending_scratch_close == Some(id) {
            self.pending_scratch_close = None;
        }
        self.active = self.active.min(self.docs.len().saturating_sub(1));
        if self.docs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.focus_editor = self.docs[self.active].editing;
        }
    }

    fn discard_scratch_tab(&mut self, id: DocId, ctx: &egui::Context) {
        if let Some(doc) = self.docs.iter().find(|d| d.doc_id() == id) {
            doc.delete_scratch_file();
        }
        self.remove_tab(id, ctx);
    }

    fn request_close(&mut self, target: CloseTarget, ctx: &egui::Context) {
        match target {
            CloseTarget::Window => {
                self.pending_scratch_close = None;
            }
            CloseTarget::Tab(id) => {
                if let Some(idx) = self.docs.iter().position(|d| d.doc_id() == id)
                    && self.docs[idx].is_scratch()
                {
                    if self.docs[idx].is_empty_scratch() {
                        self.discard_scratch_tab(id, ctx);
                    } else {
                        self.active = idx;
                        self.pending_scratch_close = Some(id);
                    }
                    return;
                }
            }
        }
        self.finish_close(
            PendingClose {
                target,
                failed: Vec::new(),
                confirming: None,
                discarded: Vec::new(),
            },
            ctx,
        );
    }

    fn finish_close(&mut self, mut pending: PendingClose, ctx: &egui::Context) {
        pending.failed.clear();
        pending.confirming = None;
        for doc in &mut self.docs {
            if matches!(pending.target, CloseTarget::Tab(id) if id != doc.doc_id()) {
                continue;
            }
            let discarded = pending
                .discarded
                .iter()
                .any(|(id, text)| *id == doc.doc_id() && text == &doc.text);
            if !discarded && !doc.autosave(true) {
                pending.failed.push(doc.doc_id());
            }
        }
        if let Some(&first) = pending.failed.first() {
            self.active = self
                .docs
                .iter()
                .position(|doc| doc.doc_id() == first)
                .unwrap_or(0);
            self.docs[self.active].editing = true;
            self.pending_close = Some(pending);
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            return;
        }
        match pending.target {
            CloseTarget::Tab(id) => self.docs.retain(|doc| doc.doc_id() != id),
            CloseTarget::Window => self.docs.clear(),
        }
        self.pending_close = None;
        self.active = self.active.min(self.docs.len().saturating_sub(1));
        if self.docs.is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn close_active(&mut self, ctx: &egui::Context) {
        if let Some(doc) = self.docs.get(self.active) {
            self.request_close(CloseTarget::Tab(doc.doc_id()), ctx);
        }
    }

    fn viewport_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.request_close(CloseTarget::Window, ctx);
        }
    }

    /// Runs the commands whose shortcut was pressed and that can run now.
    fn shortcuts(&mut self, ui: &egui::Ui) {
        if self.palette.is_some() {
            return;
        }
        for &cmd in Command::ALL {
            let Some(shortcut) = cmd.shortcut() else {
                continue;
            };
            if cmd.handled_by_egui() || !pressed(ui, &shortcut) || !self.can_run(ui.ctx(), cmd) {
                continue;
            }
            ui.input_mut(|i| i.consume_shortcut(&shortcut));
            self.run(cmd, ui.ctx());
        }
    }

    fn can_run(&self, ctx: &egui::Context, cmd: Command) -> bool {
        let Some(doc) = self.docs.get(self.active) else {
            return matches!(cmd, Command::Open | Command::NewTab);
        };
        match cmd.scope() {
            Scope::Always => true,
            Scope::Source => doc.editing,
            Scope::Table => doc.editing && doc.cursor_in_table(ctx),
        }
    }

    fn run(&mut self, cmd: Command, ctx: &egui::Context) {
        let n = self.docs.len();
        match cmd {
            Command::Palette => {
                let available = Command::ALL
                    .iter()
                    .copied()
                    .filter(|&c| self.can_run(ctx, c))
                    .collect();
                self.palette = Some(Palette::new(available));
            }
            Command::NewTab => self.new_scratch_tab(),
            Command::Open => self.open_dialog(),
            Command::Save => {
                if let Some(doc) = self.docs.get(self.active) {
                    if doc.is_scratch() {
                        self.save_dialog(self.active);
                    } else {
                        self.docs[self.active].save_explicit();
                    }
                }
            }
            Command::SaveAs => {
                self.save_dialog(self.active);
            }
            Command::CloseTab => self.close_active(ctx),
            Command::PrevTab if n > 0 => {
                self.active = (self.active + n - 1) % n;
                self.focus_editor = self.docs[self.active].editing;
            }
            Command::NextTab if n > 0 => {
                self.active = (self.active + 1) % n;
                self.focus_editor = self.docs[self.active].editing;
            }
            Command::ZoomIn => egui::gui_zoom::zoom_in(ctx),
            Command::ZoomOut => egui::gui_zoom::zoom_out(ctx),
            Command::ZoomReset => ctx.set_zoom_factor(DEFAULT_ZOOM),
            _ => {}
        }
        let Some(doc) = self.docs.get_mut(self.active) else {
            return;
        };
        match cmd {
            Command::ToggleView => {
                doc.toggle_editing();
                self.focus_editor = doc.editing;
            }
            Command::Bold => doc.format_selection(ctx, "**", "**"),
            Command::Italic => doc.format_selection(ctx, "*", "*"),
            Command::Link => doc.format_selection(ctx, "[", "]()"),
            Command::Table(op) => doc.run_table(ctx, op),
            _ => {}
        }
    }

    fn palette(&mut self, ctx: &egui::Context) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let outcome = palette.show(ctx);
        if matches!(outcome, Outcome::Open) {
            return;
        }
        self.palette = None;
        self.focus_editor = self.docs.get(self.active).is_some_and(|d| d.editing);
        match outcome {
            Outcome::Run(cmd) => self.run(cmd, ctx),
            Outcome::InsertTable(cols, rows) => {
                if let Some(doc) = self.docs.get_mut(self.active) {
                    doc.insert_table(ctx, cols, rows);
                }
            }
            Outcome::Open | Outcome::Close => {}
        }
    }

    /// Only shown with more than one tab open.
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        if self.docs.len() < 2 {
            return;
        }
        let mut close = None;
        let mut add_scratch = false;
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, doc) in self.docs.iter().enumerate() {
                    let tab = ui.selectable_label(i == self.active, doc.name());
                    if tab.clicked() {
                        self.active = i;
                        self.focus_editor = doc.editing;
                    }
                    if tab.middle_clicked() || ui.small_button("×").clicked() {
                        close = Some(i);
                    }
                }
                if ui.small_button("+").clicked() {
                    add_scratch = true;
                }
            });
        });
        if add_scratch {
            self.new_scratch_tab();
        }
        if let Some(i) = close {
            self.active = i;
            self.close_active(ui.ctx());
        }
    }

    fn receive_forwarded(&mut self, ctx: &egui::Context) {
        let Some(inbox) = &self.inbox else { return };
        let launches: Vec<Launch> = inbox.try_iter().collect();
        if launches.is_empty() {
            return;
        }
        for launch in launches {
            match launch {
                Launch::Scratch => self.focus_or_open_scratchpad(),
                Launch::Open(path) => self.open_path_or_dir(&path),
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn handle_dropped_files(&mut self, ui: &egui::Ui) {
        let paths: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for path in paths {
            self.open_path_or_dir(&path);
        }
    }

    fn scratch_close_banner(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.pending_scratch_close else {
            return;
        };
        let Some(idx) = self.docs.iter().position(|d| d.doc_id() == id) else {
            self.pending_scratch_close = None;
            return;
        };
        if !self.docs[idx].is_scratch() || self.docs[idx].is_empty_scratch() {
            self.pending_scratch_close = None;
            return;
        }
        if self.palette.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.pending_scratch_close = None;
            self.focus_editor = self.docs[self.active].editing;
            return;
        }
        let name = self.docs[idx].name();
        let mut save = false;
        let mut discard = false;
        let mut cancel = false;
        egui::Frame::side_top_panel(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    theme::YELLOW,
                    format!(
                        "Close \"{name}\"? This untitled scratchpad will be permanently deleted."
                    ),
                );
                save = ui.button("Save…").clicked();
                discard = ui.button("Discard").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if cancel {
            self.pending_scratch_close = None;
            self.focus_editor = self.docs[self.active].editing;
        } else if discard {
            self.discard_scratch_tab(id, ui.ctx());
        } else if save && self.save_dialog(idx) {
            self.remove_tab(id, ui.ctx());
        }
    }

    fn close_banner(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = &mut self.pending_close else {
            return;
        };
        let failed_labels: Vec<(DocId, String)> = pending
            .failed
            .iter()
            .filter_map(|&id| {
                self.docs
                    .iter()
                    .find(|d| d.doc_id() == id)
                    .map(|d| (id, d.display_location()))
            })
            .collect();
        let confirming_label = pending.confirming.and_then(|id| {
            self.docs
                .iter()
                .find(|d| d.doc_id() == id)
                .map(|d| (id, d.display_location()))
        });
        let mut retry = false;
        let mut cancel = false;
        let mut confirmed = false;
        egui::Frame::side_top_panel(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.colored_label(
                theme::RED,
                "Close stopped. All pending edits are still open.",
            );
            for (_, label) in &failed_labels {
                ui.label(label);
            }
            ui.horizontal_wrapped(|ui| {
                retry = ui.button("Retry close").clicked();
                cancel = ui.button("Cancel close").clicked();
                if let Some((_, label)) = &confirming_label {
                    if ui
                        .button(format!("Confirm discard unsaved edits: {label}"))
                        .clicked()
                    {
                        confirmed = true;
                    }
                    if ui.button("Keep edits").clicked() {
                        pending.confirming = None;
                    }
                } else if let Some((id, label)) = failed_labels.first()
                    && ui
                        .button(format!("Discard unsaved edits for {label}…"))
                        .clicked()
                {
                    pending.confirming = Some(*id);
                }
            });
        });
        if cancel {
            self.pending_close = None;
        } else if confirmed {
            self.confirm_discard(ui.ctx());
        } else if retry {
            let pending = self.pending_close.take().expect("pending close");
            self.finish_close(pending, ui.ctx());
        }
    }

    fn confirm_discard(&mut self, ctx: &egui::Context) {
        let Some(pending) = &mut self.pending_close else {
            return;
        };
        let Some(id) = pending.confirming.take() else {
            return;
        };
        if !pending.failed.contains(&id) {
            return;
        }
        let Some(doc) = self.docs.iter().find(|doc| doc.doc_id() == id) else {
            return;
        };
        pending.discarded.push((id, doc.text.clone()));
        let pending = self.pending_close.take().expect("pending close");
        self.finish_close(pending, ctx);
    }

    /// Region controls stay above the existing Source editor.
    fn banner(&mut self, ui: &mut egui::Ui) {
        let doc = &mut self.docs[self.active];
        if !doc.has_conflicts() && doc.error.is_none() {
            return;
        }
        egui::Frame::side_top_panel(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if doc.has_conflicts() {
                    let count = doc.conflict_count();
                    ui.colored_label(
                        theme::YELLOW,
                        if count == 0 {
                            "Incomplete MDeer markers: finish editing in Source.".to_owned()
                        } else {
                            format!("MDeer conflicts: region 1 of {count}. Edit Source or choose:")
                        },
                    );
                    if count > 0 {
                        for (label, resolution) in [
                            ("Keep mine", doc::Resolution::Mine),
                            ("Use disk", doc::Resolution::Disk),
                            ("Keep both", doc::Resolution::Both),
                        ] {
                            if ui.button(label).clicked() {
                                doc.resolve_first(resolution);
                            }
                        }
                    }
                }
            });
            if let Some(e) = doc.error.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        if doc.merge_paused {
                            theme::YELLOW
                        } else {
                            theme::RED
                        },
                        e,
                    );
                    if ui.button("Retry save").clicked() {
                        doc.autosave(true);
                    }
                });
            }
            if doc.has_conflicts() && !doc.editing && ui.button("Show Source").clicked() {
                doc.editing = true;
            }
        });
    }

    /// Relative links open as tabs (markdown) or with the system default app
    /// (anything else); `scheme://` links are left for egui to open in the browser.
    fn follow_local_links(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.docs[self.active]
            .path()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
        else {
            return;
        };
        let mut targets = Vec::new();
        ctx.output_mut(|o| {
            for cmd in &mut o.commands {
                if let OutputCommand::OpenUrl(open) = cmd
                    && let Some((path, anchor)) = local_link(&dir, &open.url)
                {
                    if is_markdown(&path) {
                        targets.push((path, anchor));
                        open.url.clear();
                    } else {
                        open.url = doc::file_url(&path);
                    }
                }
            }
            o.commands
                .retain(|c| !matches!(c, OutputCommand::OpenUrl(open) if open.url.is_empty()));
        });
        for (path, anchor) in targets {
            match self.open(&path) {
                Ok(()) => {
                    if let Some(anchor) = anchor {
                        self.docs[self.active].scroll_to(anchor);
                    }
                }
                Err(e) => self.docs[self.active].error = Some(format!("{}: {e}", path.display())),
            }
        }
    }
}

impl App {
    /// Ctrl+0 resets to our default (egui's own reset, run later in `end_pass`, would pick 1.0),
    /// and any zoom change is written straight away; write errors are ignored.
    fn persist_zoom(&mut self, ui: &egui::Ui) {
        if ui.input_mut(|i| {
            i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0))
        }) {
            ui.ctx().set_zoom_factor(DEFAULT_ZOOM);
        }
        let zoom = ui.ctx().zoom_factor();
        if zoom != self.saved_zoom {
            self.saved_zoom = zoom;
            if let Some(path) = zoom_file() {
                let _ = path.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(path, zoom.to_string());
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    fn show(&mut self, ui: &mut egui::Ui) {
        self.receive_forwarded(ui.ctx());
        self.handle_dropped_files(ui);
        self.viewport_close(ui.ctx());
        self.persist_zoom(ui);
        if self.docs.is_empty() {
            return;
        }
        let focus_change = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::WindowFocused(f) => Some(*f),
                _ => None,
            })
        });
        for doc in &mut self.docs {
            match focus_change {
                Some(true) => doc.sync_from_disk(),
                Some(false) => {
                    doc.autosave(true);
                }
                None => {
                    doc.autosave(false);
                }
            }
            if doc.edited_at.is_some() {
                ui.ctx().request_repaint_after(doc::AUTOSAVE_DELAY);
            }
        }

        self.shortcuts(ui);
        if self.docs.is_empty() {
            return;
        }
        self.palette(ui.ctx());
        self.tab_bar(ui);
        self.scratch_close_banner(ui);
        if self.docs.is_empty() {
            return;
        }
        self.close_banner(ui);
        if self.docs.is_empty() {
            return;
        }
        self.banner(ui);
        let focus = std::mem::take(&mut self.focus_editor) && self.palette.is_none();
        let doc = &mut self.docs[self.active];
        let markdown_cache = &mut self.markdown_cache;
        egui::CentralPanel::default().show(ui, |ui| {
            if doc.editing {
                doc.source_view(ui, focus);
            } else {
                let cache = markdown_cache.get_or_insert_with(doc::markdown_cache);
                doc.reading_view(ui, cache);
            }
        });
        self.follow_local_links(ui.ctx());

        let title = self.docs[self.active].title();
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Scratch,
    Files(Vec<PathBuf>),
}

/// Bare `mdeer` opens a scratchpad; `mdeer <file>...` opens files (creating new ones lazily);
/// `mdeer <dir>` opens every `.md` file in that directory.
fn resolve_args(args: &[String]) -> Result<Startup, String> {
    if args.is_empty() {
        return Ok(Startup::Scratch);
    }
    #[cfg(unix)]
    let map_arg = |a: &String| desktop::from_windows_path(a).unwrap_or_else(|| PathBuf::from(a));
    #[cfg(windows)]
    let map_arg = PathBuf::from;

    let mut files = Vec::new();
    for arg in args {
        let path = map_arg(arg);
        if path.is_dir() {
            files.extend(markdown_files_in_dir(&path)?);
        } else {
            files.push(path);
        }
    }
    Ok(Startup::Files(files))
}

fn window_icon() -> egui::IconData {
    let icon = image::load_from_memory(include_bytes!("../assets/icon-256.png"))
        .expect("bundled icon decodes")
        .into_rgba8();
    egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    }
}

/// Report to stderr, and in a dialog on Windows where release builds have no console.
fn fail(msg: &str) -> ExitCode {
    eprintln!("mdeer: {msg}");
    #[cfg(windows)]
    rfd::MessageDialog::new()
        .set_title("MDeer")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Error)
        .show();
    ExitCode::FAILURE
}

/// `--version` / `--register` / `--unregister`; `None` if `flag` is not one of them.
fn run_flag(flag: &str) -> Option<ExitCode> {
    // No window or dialog: winget's validation runs this to check the exe starts.
    if flag == "--version" {
        println!("mdeer {}", env!("CARGO_PKG_VERSION"));
        return Some(ExitCode::SUCCESS);
    }
    #[cfg(unix)]
    use desktop as platform;
    #[cfg(windows)]
    use register as platform;
    let result = match flag {
        "--register" => platform::register(),
        "--unregister" => platform::unregister(),
        _ => return None,
    };
    Some(match result {
        Ok(log) => {
            log.iter().for_each(|line| println!("{line}"));
            #[cfg(windows)]
            rfd::MessageDialog::new()
                .set_title("MDeer")
                .set_description(log.join("\n"))
                .show();
            ExitCode::SUCCESS
        }
        Err(e) => fail(&e.to_string()),
    })
}

/// WSLg has no DRM render node: Mesa probes for one, tries Zink, and only then
/// falls back, printing warnings at each step. Pin its native D3D12 driver and
/// mute EGL's probe noise. Re-exec because `set_var` is unsafe.
#[cfg(unix)]
fn wslg_gl() {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("GALLIUM_DRIVER").is_some()
        || !Path::new("/usr/lib/wsl/lib/libd3d12.so").exists()
    {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // exec only returns on failure; then carry on with Mesa's defaults.
    let _ = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("GALLIUM_DRIVER", "d3d12")
        .env("EGL_LOG_LEVEL", "fatal")
        .exec();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag] = args.as_slice()
        && let Some(code) = run_flag(flag)
    {
        return code;
    }
    let startup = match resolve_args(&args) {
        Ok(startup) => startup,
        Err(e) => return fail(&e),
    };
    let launches: Vec<Launch> = match &startup {
        Startup::Scratch => vec![Launch::Scratch],
        Startup::Files(files) => files
            .iter()
            .map(|f| Launch::Open(std::path::absolute(f).unwrap_or_else(|_| f.clone())))
            .collect(),
    };
    let socket = instance::socket_name();
    if instance::forward(&socket, &launches) {
        return ExitCode::SUCCESS;
    }
    #[cfg(unix)]
    wslg_gl();
    let listener = instance::bind(&socket);

    let mut app = App {
        docs: Vec::new(),
        active: 0,
        title: String::new(),
        inbox: None,
        pending_close: None,
        pending_scratch_close: None,
        markdown_cache: None,
        scratch_dir: scratch::dir(),
        saved_zoom: load_zoom(),
        palette: None,
        focus_editor: false,
    };
    match startup {
        Startup::Scratch => app.focus_or_open_scratchpad(),
        Startup::Files(files) => {
            for file in &files {
                if let Err(e) = app.open(file) {
                    return fail(&format!("{}: {e}", file.display()));
                }
            }
            app.active = 0;
            app.focus_editor = app.docs[0].editing;
        }
    }
    app.title = app.docs[app.active].title();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&app.title)
            .with_app_id("mdeer")
            .with_inner_size([900.0, 1000.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "mdeer",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            // egui's 12.5pt body text is tiny at 1x; Ctrl +/- adjusts and is remembered.
            cc.egui_ctx.set_zoom_factor(app.saved_zoom);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            app.inbox = listener.map(|l| instance::serve(l, move || ctx.request_repaint()));
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Modifiers = Modifiers::COMMAND;

    #[test]
    fn parse_zoom_accepts_egui_range_and_falls_back_otherwise() {
        assert_eq!(parse_zoom("1.6"), 1.6);
        assert_eq!(parse_zoom(" 2.0\n"), 2.0);
        for bad in ["", "abc", "NaN", "9", "0.1"] {
            assert_eq!(parse_zoom(bad), DEFAULT_ZOOM, "{bad:?}");
        }
    }

    struct TestFiles(PathBuf);

    impl Drop for TestFiles {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn app_fixture(name: &str, texts: &[&str]) -> (App, TestFiles) {
        let dir = std::env::current_dir()
            .unwrap()
            .join(".test-artifacts")
            .join(format!("app-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let docs = texts
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let path = dir.join(format!("{i}.md"));
                std::fs::write(&path, text).unwrap();
                Doc::open(&path).unwrap()
            })
            .collect();
        let scratch_dir = dir.join("scratch");
        (
            App {
                docs,
                active: 0,
                title: String::new(),
                inbox: None,
                pending_close: None,
                pending_scratch_close: None,
                markdown_cache: None,
                scratch_dir: Some(scratch_dir),
                saved_zoom: DEFAULT_ZOOM,
                palette: None,
                focus_editor: false,
            },
            TestFiles(dir),
        )
    }

    fn edit(doc: &mut Doc, text: &str) {
        doc.text = text.to_owned();
        doc.edited_at = Some(std::time::Instant::now());
    }

    fn fail_reads(doc: &Doc) {
        let path = doc.path().unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::create_dir(path).unwrap();
    }

    fn viewport_command(output: &egui::FullOutput, command: ViewportCommand) -> bool {
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .contains(&command)
    }

    fn click_label(
        ctx: &egui::Context,
        label: &str,
        button: egui::PointerButton,
        mut show: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 1000.0),
        ));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                ..Default::default()
            },
            &mut show,
        );
        output.textures_delta.clear();
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap_or_else(|| {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::epaint::Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                panic!("missing visible label: {label}; found {labels:?}");
            });
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect,
                events: vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: position,
                        button,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            show,
        );
        output.textures_delta.clear();
        output
    }

    #[test]
    fn tab_x_and_middle_click_both_retain_a_tab_with_failed_edits() {
        for (name, button, label) in [
            ("tab-x", egui::PointerButton::Primary, "×"),
            ("tab-middle", egui::PointerButton::Middle, "0.md"),
        ] {
            let (mut app, _files) = app_fixture(name, &["a", "b"]);
            edit(&mut app.docs[0], "pending");
            fail_reads(&app.docs[0]);
            let ctx = egui::Context::default();
            let output = click_label(&ctx, label, button, |ui| app.tab_bar(ui));
            assert!(viewport_command(&output, ViewportCommand::CancelClose));
            assert_eq!(app.docs.len(), 2);
            assert_eq!(app.docs[0].text, "pending");
            assert_eq!(app.docs[1].text, "b");
            assert!(app.pending_close.is_some());
        }
    }

    #[test]
    fn ctrl_w_retains_failed_last_tab_until_specific_discard_is_confirmed() {
        let (mut app, _files) = app_fixture("ctrl-w", &["base"]);
        edit(&mut app.docs[0], "pending");
        fail_reads(&app.docs[0]);
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: Key::W,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: CTRL,
                }],
                ..Default::default()
            },
            |ui| app.shortcuts(ui),
        );
        output.textures_delta.clear();
        assert_eq!(app.docs.len(), 1);
        assert_eq!(app.docs[0].text, "pending");
        assert!(viewport_command(&output, ViewportCommand::CancelClose));
        assert!(!viewport_command(&output, ViewportCommand::Close));
        app.confirm_discard(&ctx);
        assert_eq!(app.docs.len(), 1, "discard needs an explicit confirmation");
        let path = app.docs[0].path().unwrap().to_path_buf();
        click_label(
            &ctx,
            &format!("Discard unsaved edits for {}…", path.display()),
            egui::PointerButton::Primary,
            |ui| app.close_banner(ui),
        );
        assert_eq!(app.docs.len(), 1);
        let output = click_label(
            &ctx,
            &format!("Confirm discard unsaved edits: {}", path.display()),
            egui::PointerButton::Primary,
            |ui| app.close_banner(ui),
        );
        assert!(app.docs.is_empty());
        assert!(viewport_command(&output, ViewportCommand::Close));
        ctx.run_ui(Default::default(), |ui| app.shortcuts(ui))
            .textures_delta
            .clear();
    }

    #[test]
    fn late_failed_open_after_last_tab_closes_never_indexes_an_empty_list() {
        let (mut app, files) = app_fixture("late-open", &["base"]);
        let ctx = egui::Context::default();
        app.close_active(&ctx);
        assert!(app.docs.is_empty());
        let (sender, inbox) = std::sync::mpsc::channel();
        app.inbox = Some(inbox);
        sender
            .send(Launch::Open(files.0.join("missing-dir").join("missing.md")))
            .unwrap();
        ctx.run_ui(Default::default(), |ui| {
            app.receive_forwarded(ui.ctx());
            app.shortcuts(ui);
        })
        .textures_delta
        .clear();
        assert!(app.docs.is_empty());
    }

    #[test]
    fn native_window_close_keeps_all_tabs_after_partial_save_and_scopes_discard() {
        let (mut app, _files) = app_fixture("window", &["a", "b", "c"]);
        for (i, doc) in app.docs.iter_mut().enumerate() {
            edit(doc, &format!("pending {i}"));
        }
        fail_reads(&app.docs[1]);
        fail_reads(&app.docs[2]);
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let mut output = ctx.run_ui(input, |ui| app.viewport_close(ui.ctx()));
        output.textures_delta.clear();
        assert!(viewport_command(&output, ViewportCommand::CancelClose));
        assert_eq!(app.docs.len(), 3);
        assert_eq!(app.active, 1);
        assert!(app.docs[0].edited_at.is_none());
        assert_eq!(
            std::fs::read_to_string(app.docs[0].path().unwrap()).unwrap(),
            "pending 0",
            "earlier successful saves remain; close is not a transaction"
        );
        assert_eq!(app.pending_close.as_ref().unwrap().failed.len(), 2);
        app.pending_close.as_mut().unwrap().confirming = Some(app.docs[1].doc_id());
        app.confirm_discard(&ctx);
        assert_eq!(app.docs.len(), 3);
        assert_eq!(
            app.pending_close.as_ref().unwrap().failed,
            vec![app.docs[2].doc_id()],
            "confirming one file cannot discard another"
        );
        assert_eq!(app.docs[2].text, "pending 2");
        // A new edit invalidates an earlier document-specific discard approval.
        edit(&mut app.docs[1], "new edits after approval");
        app.pending_close.as_mut().unwrap().confirming = Some(app.docs[2].doc_id());
        app.confirm_discard(&ctx);
        assert_eq!(app.docs.len(), 3);
        assert_eq!(
            app.pending_close.as_ref().unwrap().failed,
            vec![app.docs[1].doc_id()]
        );
        app.pending_close.as_mut().unwrap().confirming = Some(app.docs[1].doc_id());
        let mut output = ctx.run_ui(Default::default(), |ui| app.confirm_discard(ui.ctx()));
        output.textures_delta.clear();
        assert!(app.docs.is_empty());
        assert!(viewport_command(&output, ViewportCommand::Close));
    }

    #[test]
    fn failed_tab_close_retains_neighbors_and_retry_saves_before_removal() {
        let (mut app, _files) = app_fixture("tab-retry", &["a", "b"]);
        app.active = 1;
        edit(&mut app.docs[1], "pending");
        let path = app.docs[1].path().unwrap().to_path_buf();
        fail_reads(&app.docs[1]);
        let ctx = egui::Context::default();
        app.close_active(&ctx);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "b").unwrap();
        click_label(&ctx, "Retry close", egui::PointerButton::Primary, |ui| {
            app.close_banner(ui)
        });
        assert_eq!(app.docs.len(), 1);
        assert_eq!(app.docs[0].text, "a");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "pending");
        assert!(app.pending_close.is_none());
        assert_eq!(app.active, 0);
    }

    #[test]
    fn region_buttons_resolve_only_one_region_above_the_existing_source_editor() {
        let first = "<<<<<<< MDeer: yours\nmine α\n=======\ndisk β\n>>>>>>> MDeer: external\n";
        let second =
            "<<<<<<< MDeer: yours\nsecond mine\n=======\nsecond disk\n>>>>>>> MDeer: external\n";
        for (name, label, expected) in [
            ("mine", "Keep mine", "mine α\n"),
            ("disk", "Use disk", "disk β\n"),
            ("both", "Keep both", "mine α\ndisk β\n"),
        ] {
            let (mut app, _files) = app_fixture(name, &[&format!("{first}middle\n{second}")]);
            let ctx = egui::Context::default();
            click_label(&ctx, label, egui::PointerButton::Primary, |ui| {
                app.banner(ui);
                egui::CentralPanel::default().show(ui, |ui| {
                    app.docs[0].source_view(ui, false);
                });
            });
            assert_eq!(app.docs[0].text, format!("{expected}middle\n{second}"));
            assert_eq!(app.docs[0].conflict_count(), 1);
            assert!(app.docs[0].autosave(true));
            assert_eq!(
                std::fs::read_to_string(app.docs[0].path().unwrap()).unwrap(),
                app.docs[0].text
            );
            assert!(app.docs[0].has_conflicts());
        }
    }

    #[test]
    fn saved_conflicts_allow_normal_window_close_and_cancel_preserves_dirty_text() {
        let marked = "<<<<<<< MDeer: yours\nmine\n=======\ndisk\n>>>>>>> MDeer: external\n";
        let (mut app, _files) = app_fixture("markers-close", &[marked]);
        assert!(app.docs[0].editing);
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.request_close(CloseTarget::Window, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(app.docs.is_empty());
        assert!(viewport_command(&output, ViewportCommand::Close));
        assert!(!viewport_command(&output, ViewportCommand::CancelClose));

        let (mut app, _files) = app_fixture("cancel-close", &["base"]);
        let ctx = egui::Context::default();
        edit(&mut app.docs[0], "keep editing");
        fail_reads(&app.docs[0]);
        app.request_close(CloseTarget::Window, &ctx);
        click_label(&ctx, "Cancel close", egui::PointerButton::Primary, |ui| {
            app.close_banner(ui)
        });
        assert!(app.pending_close.is_none());
        assert_eq!(app.docs[0].text, "keep editing");
        assert!(app.docs[0].edited_at.is_some());
        assert_eq!(app.docs.len(), 1);
    }

    fn press(modifiers: Modifiers, key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.show(ui)).textures_delta.clear();
    }

    const TABLE: &str = "| a | b |\n|---|---|\n| c | d |\n| e | f |\n";

    /// An app in Source view with the cursor after the first `after` and its char position.
    fn source_app(name: &str, text: &str, after: &str) -> (App, TestFiles, egui::Context, usize) {
        let (mut app, files) = app_fixture(name, &[text]);
        app.docs[0].editing = true;
        app.focus_editor = true;
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, vec![]);
        let at = text[..text.find(after).unwrap() + after.len()]
            .chars()
            .count();
        let id = app.docs[0].source_id();
        let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(at),
            )));
        state.store(&ctx, id);
        (app, files, ctx, at)
    }

    #[test]
    fn every_table_shortcut_matches_its_command_and_undoes_in_one_step() {
        for &cmd in Command::ALL {
            let (Command::Table(op), Some(shortcut)) = (cmd, cmd.shortcut()) else {
                continue;
            };
            let (mut app, _files, ctx, at) = source_app("table-shortcut", TABLE, "| c");
            let mut expected = TABLE.to_owned();
            table::apply(&mut expected, at..at, op).unwrap();
            frame(
                &mut app,
                &ctx,
                vec![press(shortcut.modifiers, shortcut.logical_key)],
            );
            assert_eq!(app.docs[0].text, expected, "{cmd:?}");
            frame(&mut app, &ctx, vec![press(Modifiers::COMMAND, Key::Z)]);
            assert_eq!(app.docs[0].text, TABLE, "{cmd:?} undo");
        }
    }

    #[test]
    fn alt_shift_down_inserts_a_row_instead_of_moving_it() {
        let (mut app, _files, ctx, _) = source_app("alt-shift", TABLE, "| c");
        frame(
            &mut app,
            &ctx,
            vec![press(Modifiers::ALT | Modifiers::SHIFT, Key::ArrowDown)],
        );
        assert!(
            app.docs[0]
                .text
                .contains("| c   | d   |\n|     |     |\n| e")
        );
    }

    #[test]
    fn table_shortcuts_outside_tables_are_left_to_the_editor() {
        let (mut app, _files, ctx, _) = source_app("outside", "plain words", "plain");
        assert!(!app.can_run(&ctx, Command::Table(table::Op::DeleteRow)));
        let mut left = 0;
        ctx.run_ui(
            egui::RawInput {
                events: vec![press(CTRL | Modifiers::SHIFT, Key::Backspace)],
                ..Default::default()
            },
            |ui| {
                app.shortcuts(ui);
                left = ui.input(|i| i.events.len());
            },
        )
        .textures_delta
        .clear();
        assert_eq!(left, 1);
        app.docs[0].editing = false;
        assert!(!app.can_run(&ctx, Command::InsertTable));
    }

    #[test]
    fn palette_runs_table_commands_and_inserts_a_sized_table() {
        let (mut app, _files, ctx, at) = source_app("palette", TABLE, "| c");
        frame(&mut app, &ctx, vec![press(CTRL, Key::P)]);
        assert!(app.palette.is_some());
        frame(&mut app, &ctx, vec![egui::Event::Text("delete col".into())]);
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Enter)]);
        assert!(app.palette.is_none());
        let mut expected = TABLE.to_owned();
        table::apply(&mut expected, at..at, table::Op::DeleteCol).unwrap();
        assert_eq!(app.docs[0].text, expected);

        let (mut app, _files, ctx, _) = source_app("palette-insert", "intro", "intro");
        frame(&mut app, &ctx, vec![press(CTRL, Key::P)]);
        frame(
            &mut app,
            &ctx,
            vec![egui::Event::Text("insert table".into())],
        );
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Enter)]);
        assert!(app.palette.is_some(), "asks for the size");
        // The prefilled 3x2 is selected, so typing replaces it.
        frame(&mut app, &ctx, vec![egui::Event::Text("4x1".into())]);
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Enter)]);
        assert!(app.palette.is_none());
        assert_eq!(
            app.docs[0].text,
            "intro\n\n|     |     |     |     |\n| --- | --- | --- | --- |\n|     |     |     |     |\n"
        );
        // Typing lands in the first header cell.
        frame(&mut app, &ctx, vec![egui::Event::Text("Name".into())]);
        assert!(app.docs[0].text.starts_with("intro\n\n| Name"));
    }

    #[test]
    fn palette_lists_app_commands_and_escape_closes_it() {
        let (mut app, _files, ctx, _) = source_app("palette-zoom", "text", "text");
        let zoom = ctx.zoom_factor();
        frame(&mut app, &ctx, vec![press(CTRL, Key::P)]);
        frame(&mut app, &ctx, vec![egui::Event::Text("zoom in".into())]);
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Enter)]);
        frame(&mut app, &ctx, vec![]);
        assert!(ctx.zoom_factor() > zoom);
        frame(&mut app, &ctx, vec![press(CTRL, Key::P)]);
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Escape)]);
        assert!(app.palette.is_none());
        // Ctrl+B still bolds through the shared command list.
        frame(&mut app, &ctx, vec![press(CTRL, Key::B)]);
        assert_eq!(app.docs[0].text, "text****");
    }

    #[test]
    fn local_links() {
        let dir = Path::new("/notes");
        assert_eq!(local_link(dir, "https://x.org/a.md"), None);
        assert_eq!(local_link(dir, "mailto:a@b.c"), None);
        assert_eq!(local_link(dir, "#top"), None);
        assert_eq!(
            local_link(dir, "sub/My%20Note.md#intro"),
            Some((dir.join("sub/My Note.md"), Some("intro".into())))
        );
        assert_eq!(
            local_link(dir, "../a.md"),
            Some((dir.join("../a.md"), None))
        );
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b%zz%"), "a b%zz%");
        assert_eq!(percent_decode("%C3%A9"), "é");
    }

    #[test]
    fn resolve_args_maps_bare_launch_to_scratch_and_expands_directories() {
        assert_eq!(resolve_args(&[]), Ok(Startup::Scratch));

        let dir = std::env::current_dir()
            .unwrap()
            .join(".test-artifacts")
            .join(format!("app-args-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir_arg = vec![dir.display().to_string()];
        assert!(resolve_args(&dir_arg).unwrap_err().contains("no .md files"));

        std::fs::write(dir.join("b.md"), "b").unwrap();
        std::fs::write(dir.join("A.md"), "a").unwrap();
        std::fs::write(dir.join("ignore.txt"), "x").unwrap();
        assert_eq!(
            resolve_args(&dir_arg),
            Ok(Startup::Files(vec![dir.join("A.md"), dir.join("b.md")]))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scratchpad_persists_across_window_close_and_stays_lazy_without_reading_cache() {
        let (mut app, files) = app_fixture("scratch-persist", &[]);
        let ctx = egui::Context::default();
        app.focus_or_open_scratchpad();
        assert_eq!(app.docs.len(), 1);
        assert!(app.docs[0].is_scratch());
        assert!(app.docs[0].editing);
        assert!(app.focus_editor);

        frame(&mut app, &ctx, vec![]);
        assert!(
            app.markdown_cache.is_none(),
            "Source view scratchpad must not initialize CommonMarkCache"
        );

        edit(&mut app.docs[0], "# First idea\nhello");
        // Second scratchpad via Ctrl+N stays empty and should not persist.
        frame(&mut app, &ctx, vec![press(CTRL, Key::N)]);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);

        // Window close saves non-empty scratchpads silently without prompting.
        let mut output = ctx.run_ui(Default::default(), |ui| {
            app.request_close(CloseTarget::Window, ui.ctx());
        });
        output.textures_delta.clear();
        assert!(app.docs.is_empty());
        assert!(app.pending_close.is_none());
        assert!(app.pending_scratch_close.is_none());
        assert!(viewport_command(&output, ViewportCommand::Close));

        // Reopening bare mdeer restores the non-empty scratchpad in Source view.
        let mut reopened = App {
            docs: Vec::new(),
            active: 0,
            title: String::new(),
            inbox: None,
            pending_close: None,
            pending_scratch_close: None,
            markdown_cache: None,
            scratch_dir: Some(files.0.join("scratch")),
            saved_zoom: DEFAULT_ZOOM,
            palette: None,
            focus_editor: false,
        };
        reopened.focus_or_open_scratchpad();
        assert_eq!(reopened.docs.len(), 1);
        assert_eq!(reopened.docs[0].text, "# First idea\nhello");
        assert_eq!(reopened.docs[0].name(), "First idea");
        assert!(reopened.docs[0].editing);

        // Toggle to Reading view initializes the shared cache lazily.
        frame(&mut reopened, &ctx, vec![press(CTRL, Key::E)]);
        assert!(!reopened.docs[0].editing);
        assert!(reopened.markdown_cache.is_some());
    }

    #[test]
    fn scratchpad_tab_close_prompts_only_when_non_empty_and_discard_deletes_storage() {
        let (mut app, _files) = app_fixture("scratch-close", &["file"]);
        let ctx = egui::Context::default();
        app.new_scratch_tab();
        // Empty scratchpad closes silently.
        app.close_active(&ctx);
        assert_eq!(app.docs.len(), 1);
        assert!(app.pending_scratch_close.is_none());

        // Non-empty scratchpad asks via non-modal inline banner.
        app.new_scratch_tab();
        edit(&mut app.docs[1], "# Draft\nnotes");
        assert!(app.docs[1].autosave(true));
        let storage = app.docs[1].scratch_storage().unwrap().to_path_buf();
        assert!(storage.exists());

        app.close_active(&ctx);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.pending_scratch_close, Some(app.docs[1].doc_id()));

        // Escape cancels the banner cleanly.
        frame(&mut app, &ctx, vec![press(Modifiers::NONE, Key::Escape)]);
        assert!(app.pending_scratch_close.is_none());
        assert_eq!(app.docs.len(), 2);

        // Discard permanently removes storage and closes the tab.
        app.close_active(&ctx);
        click_label(&ctx, "Discard", egui::PointerButton::Primary, |ui| {
            app.scratch_close_banner(ui)
        });
        assert_eq!(app.docs.len(), 1);
        assert!(app.pending_scratch_close.is_none());
        assert!(!storage.exists());
    }

    #[test]
    fn warm_scratch_ipc_loads_persisted_scratchpads_once_and_reuses_open_tab() {
        let (mut app, files) = app_fixture("warm-scratch", &["real file"]);
        let scratch_dir = files.0.join("scratch");
        std::fs::create_dir_all(&scratch_dir).unwrap();
        let saved = scratch::next_path(&scratch_dir);
        std::fs::write(&saved, "# Saved earlier\n").unwrap();

        // Cold open of real file did not load persisted scratchpads.
        assert_eq!(app.docs.len(), 1);

        let (tx, rx) = std::sync::mpsc::channel();
        app.inbox = Some(rx);
        let ctx = egui::Context::default();

        // Bare `mdeer` while running restores persisted scratchpads and focuses them.
        tx.send(Launch::Scratch).unwrap();
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert_eq!(app.docs[1].text, "# Saved earlier\n");

        // Running bare `mdeer` again reuses the existing scratchpad without duplicating.
        app.active = 0;
        tx.send(Launch::Scratch).unwrap();
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert!(app.docs[1].editing);
    }

    #[test]
    fn tab_bar_plus_button_and_save_as_duplicate_guard() {
        let (mut app, files) = app_fixture("plus-save-as", &["a", "b"]);
        let ctx = egui::Context::default();
        click_label(&ctx, "+", egui::PointerButton::Primary, |ui| {
            app.tab_bar(ui)
        });
        assert_eq!(app.docs.len(), 3);
        assert_eq!(app.active, 2);
        assert!(app.docs[2].is_scratch());

        // Refuses Save As onto a path already open in another tab.
        let existing = app.docs[0].path().unwrap().to_path_buf();
        assert!(app.save_doc_to(2, &existing).is_err());

        // Succeeds saving to a fresh path.
        edit(&mut app.docs[2], "# Fresh\n");
        let fresh = files.0.join("fresh.md");
        app.save_doc_to(2, &fresh).unwrap();
        assert!(!app.docs[2].is_scratch());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "# Fresh\n");
    }

    #[derive(Debug)]
    struct TestDroppedFile(PathBuf);

    impl egui::DroppedFile for TestDroppedFile {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|e| e.to_string())
        }
    }

    #[test]
    fn dropped_file_opens_in_a_new_tab() {
        let (mut app, files) = app_fixture("drop", &["first"]);
        let extra = files.0.join("dropped.md");
        std::fs::write(&extra, "# Dropped\n").unwrap();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            dropped_files: vec![std::sync::Arc::new(TestDroppedFile(extra.clone()))],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.show(ui)).textures_delta.clear();
        assert_eq!(app.docs.len(), 2);
        assert_eq!(app.active, 1);
        assert_eq!(app.docs[1].text, "# Dropped\n");
    }
}
