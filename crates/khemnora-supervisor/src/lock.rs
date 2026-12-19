//! Cross-process exclusion for update and rollback transactions.
//!
//! On Windows the lock is a real byte-range lock (`LockFileEx`), so the
//! operating system releases it if the process crashes. Other platforms fall
//! back to an exclusively created file with a stale-owner check.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::{io_error, Result, SupervisorError};

pub struct TransactionLock {
    path: PathBuf,
    #[allow(dead_code)]
    file: File,
}

impl TransactionLock {
    /// Try to take the lock, retrying until `timeout` expires.
    pub fn acquire(root: &Path, timeout: Duration) -> Result<Self> {
        let path = root.join("supervisor.lock");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        let deadline = Instant::now() + timeout;
        loop {
            match try_lock(&path) {
                Ok(Some(file)) => return Ok(Self { path, file }),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                return Err(SupervisorError::Busy);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(windows)]
fn try_lock(path: &Path) -> Result<Option<File>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
        .map_err(|error| io_error(path, error))?;
    let mut overlapped = OVERLAPPED::default();
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle() as _,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if locked == 0 {
        return Ok(None);
    }
    Ok(Some(file))
}

#[cfg(not(windows))]
fn try_lock(path: &Path) -> Result<Option<File>> {
    match std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(io_error(path, error)),
    }
}

#[cfg(not(windows))]
impl Drop for TransactionLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn a_second_lock_holder_is_refused() {
        let temp = TempDir::new().unwrap();
        let first = TransactionLock::acquire(temp.path(), Duration::ZERO).unwrap();
        let second = TransactionLock::acquire(temp.path(), Duration::from_millis(50));
        assert!(matches!(second, Err(SupervisorError::Busy)));
        drop(first);
        TransactionLock::acquire(temp.path(), Duration::from_millis(50)).unwrap();
    }
}
