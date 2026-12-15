//! Untitled scratchpads: per-user storage paths, persistence listing, and title derivation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_TITLE_CHARS: usize = 28;

/// Directory where untitled scratchpads autosave silently between bare `mdeer` launches.
pub fn dir() -> Option<PathBuf> {
    // Tests drive `App` directly and inject a temp dir; never touch the user's real scratchpads.
    if cfg!(test) {
        return None;
    }
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))?;
    #[cfg(not(windows))]
    let base = match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => d,
        None => PathBuf::from(std::env::var_os("HOME")?)
            .join(".local/share")
            .into_os_string(),
    };
    Some(PathBuf::from(base).join("mdeer").join("scratch"))
}

/// Allocates a unique, creation-ordered `.md` path inside `dir`.
pub fn next_path(dir: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    loop {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("{millis:016x}-{seq:04x}.md"));
        if !candidate.exists() {
            return candidate;
        }
    }
}

/// Lists persisted scratchpad `.md` files in `dir`, ordered oldest-first by filename.
pub fn list_persisted(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    files
}

/// Tab label / window title derived from the first non-empty line, falling back to `Untitled`.
pub fn title(text: &str) -> String {
    let Some(first) = text
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
    else {
        return "Untitled".to_owned();
    };
    if first.chars().count() <= MAX_TITLE_CHARS {
        first.to_owned()
    } else {
        let prefix: String = first.chars().take(MAX_TITLE_CHARS - 1).collect();
        format!("{}…", prefix.trim_end())
    }
}

/// Default `.md` filename suggested in the Save dialog for a scratchpad.
pub fn suggested_filename(text: &str) -> String {
    let raw = title(text);
    if raw == "Untitled" {
        return "untitled.md".to_owned();
    }
    let raw = raw.trim_end_matches('…');
    let mut cleaned = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        let forbidden =
            matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control();
        if forbidden || ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    let stem = cleaned.trim_end_matches([' ', '.']);
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if stem.is_empty() || reserved {
        "untitled.md".to_owned()
    } else {
        format!("{stem}.md")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_uses_first_non_empty_line_and_strips_heading_markers() {
        assert_eq!(title(""), "Untitled");
        assert_eq!(title("   \n\t\n###  \n"), "Untitled");
        assert_eq!(title("\n\n##  Meeting notes  \nbody"), "Meeting notes");
        assert_eq!(title("quick paste"), "quick paste");
        let long = "# This is a noticeably long heading for a quick scratchpad note";
        let got = title(long);
        assert!(got.ends_with('…'));
        assert!(got.chars().count() <= MAX_TITLE_CHARS);
    }

    #[test]
    fn suggested_filename_sanitizes_invalid_characters() {
        assert_eq!(suggested_filename(""), "untitled.md");
        assert_eq!(
            suggested_filename("# Q4: Plan / Notes?"),
            "Q4 Plan Notes.md"
        );
        assert_eq!(suggested_filename("CON"), "untitled.md");
        assert_eq!(suggested_filename("trailing..."), "trailing.md");
    }

    #[test]
    fn list_persisted_orders_by_creation_and_ignores_temp_files() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(".test-artifacts")
            .join(format!("scratch-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = next_path(&dir);
        let second = next_path(&dir);
        std::fs::write(&first, "one").unwrap();
        std::fs::write(&second, "two").unwrap();
        std::fs::write(dir.join(".mdeer-1-0.tmp"), "tmp").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignore").unwrap();

        let listed = list_persisted(&dir);
        assert_eq!(listed, vec![first, second]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
