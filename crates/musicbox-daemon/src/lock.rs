use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

use rustix::fs::{FlockOperation, flock};

/// Single-owner exclusive `flock` guard making the daemon and TUI mutually exclusive.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn try_acquire(lock_path: &Path) -> Option<Self> {
        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .ok()?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }

        if flock(&file, FlockOperation::NonBlockingLockExclusive).is_err() {
            return None;
        }
        let _ = file.set_len(0);
        let _ = write!(file, "{}", std::process::id());
        let _ = file.flush();
        Some(Self { _file: file })
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        let _ = flock(&self._file, FlockOperation::Unlock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_instance_lock_exclusivity() {
        let dir = tempfile::tempdir().unwrap();
        let lock_path = dir.path().join("musicboxd.lock");
        let lock1 = InstanceLock::try_acquire(&lock_path);
        assert!(lock1.is_some());
        let lock2 = InstanceLock::try_acquire(&lock_path);
        assert!(lock2.is_none());
        drop(lock1);
        let lock3 = InstanceLock::try_acquire(&lock_path);
        assert!(lock3.is_some());
    }
}
