//! One desktop instance per application data directory.
use std::{
    fs::{self, File, TryLockError},
    io,
    path::Path,
};

/// Hold the file until shutdown. Never unlink it: concurrent launches must
/// lock the same file, and the OS releases the lock even after a crash.
pub fn acquire(dir: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(dir)?;
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(dir.join("instance.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_launch_is_blocked_only_while_the_profile_is_in_use() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("profile");
        let first = acquire(&dir)?.unwrap();
        assert!(acquire(&dir)?.is_none());
        assert!(acquire(&root.path().join("other"))?.is_some());
        drop(first);
        assert!(acquire(&dir)?.is_some());
        Ok(())
    }

    #[test]
    fn inaccessible_lock_is_not_mistaken_for_another_instance() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        fs::create_dir(dir.path().join("instance.lock"))?;
        assert!(acquire(dir.path()).is_err());
        Ok(())
    }
}
