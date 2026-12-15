//! `mdeer --register` / `--unregister`: per-user (HKCU) `.md` file association and
//! Start Menu shortcut, no admin needed.
//!
//! Windows 10+ won't let programs set the default app silently; this makes MDeer the
//! default only if the user never picked one, and always adds it to "Open with".

use std::io;
use std::path::{Path, PathBuf};

use winreg::{HKCU, RegKey};

const PROG_ID: &str = "MDeer.md";
const EXTENSIONS: [&str; 2] = [".md", ".markdown"];
const DESCRIPTION: &str = "Lightweight markdown reader and editor";

/// Returns what was done, like `desktop::register` on Linux.
pub fn register() -> io::Result<Vec<String>> {
    let exe = std::env::current_exe()?;
    register_in(&classes()?, &format!("\"{}\" \"%1\"", exe.display()))?;
    let lnk = start_menu_shortcut()?;
    create_shortcut(&exe, &lnk)?;
    Ok(vec![
        "MDeer is now registered for .md files.".into(),
        format!("Added Start Menu shortcut at {}.", lnk.display()),
    ])
}

pub fn unregister() -> io::Result<Vec<String>> {
    unregister_in(&classes()?)?;
    let lnk = start_menu_shortcut()?;
    remove_shortcut(&lnk)?;
    Ok(vec![
        "MDeer's .md registration was removed.".into(),
        "Removed Start Menu shortcut.".into(),
    ])
}

fn start_menu_shortcut() -> io::Result<PathBuf> {
    let appdata =
        std::env::var_os("APPDATA").ok_or_else(|| io::Error::other("APPDATA is not set"))?;
    Ok(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\MDeer.lnk"))
}

fn create_shortcut(exe: &Path, lnk: &Path) -> io::Result<()> {
    if let Some(parent) = lnk.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut shortcut = lnks::Shortcut::new(exe);
    shortcut.description = Some(DESCRIPTION.to_owned());
    shortcut
        .save(lnk)
        .map_err(|e| io::Error::other(e.to_string()))
}

fn remove_shortcut(lnk: &Path) -> io::Result<()> {
    match std::fs::remove_file(lnk) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn classes() -> io::Result<RegKey> {
    Ok(HKCU.create_subkey(r"Software\Classes")?.0)
}

fn register_in(classes: &RegKey, command: &str) -> io::Result<()> {
    let (prog, _) = classes.create_subkey(PROG_ID)?;
    prog.set_value("", &"Markdown document")?;
    prog.create_subkey(r"shell\open\command")?
        .0
        .set_value("", &command)?;
    for ext in EXTENSIONS {
        let (key, _) = classes.create_subkey(ext)?;
        if key
            .get_value::<String, _>("")
            .unwrap_or_default()
            .is_empty()
        {
            key.set_value("", &PROG_ID)?;
        }
        key.create_subkey("OpenWithProgids")?
            .0
            .set_value(PROG_ID, &"")?;
    }
    Ok(())
}

fn unregister_in(classes: &RegKey) -> io::Result<()> {
    for ext in EXTENSIONS {
        let Ok((key, _)) = classes.create_subkey(ext) else {
            continue;
        };
        if key.get_value::<String, _>("").is_ok_and(|v| v == PROG_ID) {
            key.delete_value("")?;
        }
        if let Ok(progids) =
            key.open_subkey_with_flags("OpenWithProgids", winreg::enums::KEY_ALL_ACCESS)
        {
            let _ = progids.delete_value(PROG_ID);
        }
    }
    match classes.delete_subkey_all(PROG_ID) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_roundtrip_in_scratch_key() {
        let root = r"Software\mdeer-test";
        let _ = HKCU.delete_subkey_all(root);
        let (classes, _) = HKCU.create_subkey(root).unwrap();

        register_in(&classes, r#""C:\mdeer.exe" "%1""#).unwrap();
        let cmd: String = classes
            .open_subkey(r"MDeer.md\shell\open\command")
            .unwrap()
            .get_value("")
            .unwrap();
        assert_eq!(cmd, r#""C:\mdeer.exe" "%1""#);
        let default: String = classes.open_subkey(".md").unwrap().get_value("").unwrap();
        assert_eq!(default, PROG_ID);

        unregister_in(&classes).unwrap();
        assert!(classes.open_subkey(PROG_ID).is_err());
        assert!(
            classes
                .open_subkey(".md")
                .unwrap()
                .get_value::<String, _>("")
                .is_err()
        );
        HKCU.delete_subkey_all(root).unwrap();
    }

    #[test]
    fn start_menu_shortcut_roundtrips() {
        let dir = std::env::temp_dir().join(format!("mdeer-lnk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lnk = dir.join("MDeer.lnk");
        let exe = std::env::current_exe().unwrap();
        create_shortcut(&exe, &lnk).unwrap();
        assert!(lnk.exists());
        let loaded = lnks::Shortcut::load(&lnk).unwrap();
        assert_eq!(loaded.description.as_deref(), Some(DESCRIPTION));
        remove_shortcut(&lnk).unwrap();
        assert!(!lnk.exists());
        remove_shortcut(&lnk).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
