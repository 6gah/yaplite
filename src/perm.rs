//! Private files: the Discord login and the gate's secret.
//!
//! On Unix they are mode 0600 and their folder 0700, and a file that others
//! can read is refused. On Windows there are no such modes: the files live in
//! the user's own profile folder (`%APPDATA%`), whose access list already
//! admits only that user, SYSTEM and administrators, and new files inherit it.
//! Keep the data folder inside your profile; nothing here can check it.

use std::{fs, io, path::Path};

/// Creates a new file only its owner can read; fails if it exists.
pub fn create_private(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Makes a folder owner-only where the system has modes.
pub fn private_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// The file's mode if others can read it (so it must be refused), else None.
/// Always None where there are no modes.
pub fn open_mode(path: &Path) -> io::Result<Option<u32>> {
    let meta = fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Ok(Some(mode & 0o777));
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(None)
}
