//! Kalino's folder: what Kalino keeps of the user's on a computer, in one place of the user's own. Its settings, API
//! keys and sign-ins, the agent's token, each run's record, and what it unpacks to run; and, unless the user chose
//! another folder for them (INSTALL_VARIABLE), the versions an installer put there (<folder>/<version>/, its record
//! beside the program). Outside it, each where its system has such things: the voice models in Hugging Face's cache,
//! the kalino command in ~/.local/bin, Kalino.app among a Mac's applications, the entry among a Linux desktop's
//! applications.
//!
//! The folder is the one KALINO_HOME names, else ~/.kalino on macOS and Linux and %LOCALAPPDATA%\Kalino on Windows,
//! wherever the program is: as Windows software keeps its settings in the user's folder whichever disk it was
//! installed on. The one rule for the core and its agents (the Mac's agent, in Swift, keeps its own copy:
//! client/mac/Sources/KalinoCore/Folder.swift).

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The variable that names Kalino's folder.
pub const VARIABLE: &str = "KALINO_HOME";

/// The variable that names the folder an installer puts the versions in, where it is not Kalino's folder: a disk of
/// the user's choice. kalino update names it for the installer as the folder its own version is in.
pub const INSTALL_VARIABLE: &str = "KALINO_INSTALL_DIR";

/// An installer's record of an install, in its version's folder beside the program: the package's SHA-256, then the
/// files it put there.
pub const RECORD: &str = "installed.txt";

/// The core's settings file, in Kalino's folder (the language is kept in it, and the rest of config's).
pub const SETTINGS: &str = "settings.json";

/// The agent's token, in Kalino's folder: the core reads it and its agent on this computer writes it.
pub const TOKEN: &str = "agent.token";

/// The agent's log, where it has no console to write to (the Windows agent's, in Kalino's folder).
pub const AGENT_LOG: &str = "agent.log";

/// The Windows agent's own settings in Kalino's folder (its panel shown or not, and where), apart from the core's
/// settings.json.
pub const WINDOW: &str = "window.json";

/// The user's home folder.
pub fn user_home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// Kalino's folder, for this process.
pub fn kalino() -> PathBuf {
    kalino_for(&|name| std::env::var_os(name), &user_home())
}

/// This program, as the system started it: a link followed to the file, written plain.
pub fn program() -> PathBuf {
    std::env::current_exe().map(|p| p.canonicalize().map_or(p, plain)).unwrap_or_default()
}

/// The path as Python resolves it and as a user writes it: on Windows without the \\?\ that canonicalize puts in front,
/// so the core and its agents keep the same mark for a file.
pub fn plain(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix("\\\\?\\") {
        Some(rest) if rest.starts_with("UNC\\") => PathBuf::from(format!("\\\\{}", &rest[4..])),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Kalino's folder for a process with the environment `var` gives, in the home folder `home`.
pub fn kalino_for(var: &dyn Fn(&str) -> Option<OsString>, home: &Path) -> PathBuf {
    if let Some(named) = var(VARIABLE).filter(|v| !v.is_empty()) {
        return PathBuf::from(named);
    }
    if cfg!(windows) {
        let local = var("LOCALAPPDATA").filter(|v| !v.is_empty()).map_or_else(|| home.join("AppData").join("Local"),
                                                                             PathBuf::from);
        return local.join("Kalino");
    }
    home.join(".kalino")
}

/// The folder of versions an installed program is in (Kalino's folder, or the one the user chose for them): the one
/// above its own, which has the installer's record.
pub fn versions_of(program: &Path) -> Option<PathBuf> {
    let folder = program.parent()?;
    if !folder.join(RECORD).is_file() {
        return None;
    }
    folder.parent().map(Path::to_path_buf)
}

/// The agent's token on this computer.
pub fn agent_token() -> PathBuf {
    kalino().join(TOKEN)
}

/// The folder, made when missing: its own folders as the system makes them, itself readable by the user alone.
pub fn private_folder(folder: &Path) -> io::Result<()> {
    if folder.is_dir() {
        return Ok(());
    }
    if let Some(up) = folder.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(up)?;
    }
    match private_builder().create(folder) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => Ok(()),
        done => done,
    }
}

/// What makes a folder readable by the user alone, where the system has such modes.
#[cfg(unix)]
fn private_builder() -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

#[cfg(not(unix))]
fn private_builder() -> fs::DirBuilder {
    fs::DirBuilder::new()
}
