//! Persistence for XDG Desktop Portal `restore_token` under `~/.kalino/` (or `KALINO_HOME`).
//!
//! Stored with restrictive permissions (`0600`) inside a `0700` directory so subsequent launches
//! can reuse Portal ScreenCast + RemoteDesktop authorization without re-prompting the user.

use kalino_agent_core::folder;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// File name inside Kalino's folder (`~/.kalino` or `KALINO_HOME`).
pub const RESTORE_TOKEN_FILE: &str = "wayland_restore_token";

/// Default path for the persisted Wayland Portal restore token.
pub fn default_path() -> PathBuf {
    folder::kalino().join(RESTORE_TOKEN_FILE)
}

/// Load the saved restore token from the default path, if present and non-empty.
pub fn load() -> Option<String> {
    load_from(&default_path())
}

/// Save a restore token to the default path with `0600` permissions.
pub fn save(token: &str) -> io::Result<()> {
    save_to(&default_path(), token)
}

/// Load a restore token from `path`, returning `None` if missing, unreadable, or blank.
pub fn load_from(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Persist `token` atomically to `path` with `0600` permissions (and `0700` parent directory).
pub fn save_to(path: &Path, token: &str) -> io::Result<()> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        folder::private_folder(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| RESTORE_TOKEN_FILE.to_string());
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut f = opts.open(&tmp)?;
        // Enforce 0600 explicitly even if the temp file already existed with looser mode.
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(trimmed.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Remove the saved restore token file at the default path if it exists.
pub fn clear() -> io::Result<()> {
    clear_at(&default_path())
}

/// Remove a saved restore token file if it exists.
pub fn clear_at(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "kalino-wayland-token-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn save_load_and_clear_restore_token_with_0600_permissions() {
        let dir = unique_test_dir("perms");
        let path = dir.join(RESTORE_TOKEN_FILE);

        assert_eq!(load_from(&path), None);

        save_to(&path, "  token-abc-123  ").expect("save_to should succeed");
        assert_eq!(load_from(&path).as_deref(), Some("token-abc-123"));

        let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "parent directory should be 0700");

        let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600, "restore token file should be 0600");

        // Overwriting with a new token replaces cleanly and preserves 0600.
        save_to(&path, "token-def-456").expect("overwrite should succeed");
        assert_eq!(load_from(&path).as_deref(), Some("token-def-456"));
        let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);

        clear_at(&path).expect("clear_at should succeed");
        assert_eq!(load_from(&path), None);
        // Clearing again when missing is a no-op.
        clear_at(&path).expect("clear_at missing should succeed");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blank_token_is_ignored_on_save_and_load() {
        let dir = unique_test_dir("blank");
        let path = dir.join(RESTORE_TOKEN_FILE);

        save_to(&path, "   ").expect("blank save is no-op");
        assert!(!path.exists());

        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "  \n\t ").unwrap();
        assert_eq!(load_from(&path), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
