//! The UI state file's I/O (TD-0009 §5.4, A5.5): `ProgramData\DismPro\ui\state.v1` on the running
//! Windows' volume, never on an offline target. The encoding is `dpro_app::prefs`.
//!
//! - **Reading** is one bounded read ([`prefs::MAX_BYTES`]) through
//!   `security::read_admin_only_file`, which refuses a folder or file that Administrators don't
//!   own or that someone else may change. Anything wrong reads as the defaults.
//! - **Writing** makes sure both folders are admin-only first (a folder someone else owns is left
//!   alone and nothing is written), writes a temporary file beside the real one, flushes it, and
//!   renames it over the real one, so a crash leaves the old file or the new one, never half. The
//!   folder's inheritable admin-only ACL covers both files.

use std::{
    fs::File,
    io::{self, Write as _},
    path::PathBuf,
};

use dpro_app::prefs::{self, UiState};
use dpro_core::OsError;
use dpro_engine::paths;
use dpro_win::{security, system};

const FILE: &str = "state.v1";
const TEMP: &str = "state.v1.tmp";

/// The `ui` folder, from the running Windows' folder.
fn dir() -> Option<PathBuf> {
    let windows = system::windows_directory().ok()?;
    Some(paths::state_dir(windows.parent()?).join("ui"))
}

/// The saved state, or the defaults if there's none or it can't be trusted. `known` says which
/// command ids this build has.
pub(crate) fn load(known: impl Fn(&str) -> bool) -> UiState {
    let Some(dir) = dir() else {
        return UiState::default();
    };
    let max = u64::try_from(prefs::MAX_BYTES).unwrap_or(u64::MAX);
    match security::read_admin_only_file(&dir.join(FILE), max) {
        Ok(Some(bytes)) => UiState::decode(&bytes, known),
        Ok(None) | Err(_) => UiState::default(),
    }
}

/// Writes `state`.
///
/// # Errors
/// The folder isn't admin-only (or can't be made so), or the write or rename failed.
pub(crate) fn save(state: &UiState) -> Result<(), dpro_win::Error> {
    let dir = dir().ok_or_else(|| {
        os_error(
            &io::Error::from(io::ErrorKind::NotFound),
            "GetWindowsDirectoryW",
        )
    })?;
    if let Some(parent) = dir.parent() {
        security::ensure_admin_only_dir(parent)?;
    }
    security::ensure_admin_only_dir(&dir)?;
    let temp = dir.join(TEMP);
    let write = || -> io::Result<()> {
        let mut file = File::create(&temp)?;
        file.write_all(&state.encode())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, dir.join(FILE))
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        os_error(&e, "MoveFileExW")
    })
}

/// An I/O error as the OS error it carries.
fn os_error(e: &io::Error, api: &'static str) -> dpro_win::Error {
    let code = e
        .raw_os_error()
        .and_then(|c| u32::try_from(c).ok())
        .unwrap_or(0);
    OsError::from_win32(code, api).into()
}
