//! How ShellRS's own files are read and written: plainly, until the app
//! installs something that seals them.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

/// Whole files, read and replaced in one step each.
pub trait Files: Send + Sync + 'static {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
}

static FILES: OnceLock<Arc<dyn Files>> = OnceLock::new();

/// Read and write through `files` from now on. Once per process.
pub fn install(files: Arc<dyn Files>) {
    let _ = FILES.set(files);
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    match FILES.get() {
        Some(files) => files.read(path),
        None => std::fs::read(path),
    }
}

/// Replace the file at `path`, making its folder if need be.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match FILES.get() {
        Some(files) => files.write(path, bytes),
        None => replace(path, bytes),
    }
}

/// Replace a file through a temporary one beside it, so that a reader or a
/// crash sees the old file or the new one, never half of either. Only the
/// user may read it.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = temporary_path(path);
    let mut file = private_file(&temporary)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

pub(crate) fn temporary_path(path: &Path) -> PathBuf {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

fn private_file(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_temporary_file_must_belong_to_this_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        replace(&path, b"one").unwrap();
        assert_eq!(
            private_file(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"one");
        replace(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
