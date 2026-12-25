use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub fn parent_dir_or_current(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Syncs a directory entry after rename/remove while tolerating filesystems
/// (such as Kobo's `/mnt/onboard` FAT32) where directory fsync returns
/// `InvalidInput` or `Unsupported`.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    let directory = File::open(dir)?;
    match directory.sync_all() {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == io::ErrorKind::InvalidInput
                || error.kind() == io::ErrorKind::Unsupported =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn write_atomic_with<F>(path: &Path, write_fn: F) -> io::Result<()>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let parent = parent_dir_or_current(path);
    let tmp = append_path_suffix(path, ".tmp");

    let result = (|| -> io::Result<()> {
        fs::create_dir_all(parent)?;
        {
            let mut file = File::create(&tmp)?;
            write_fn(&mut file)?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        sync_dir(parent)?;
        Ok(())
    })();

    if result.is_err() {
        if let Err(cleanup_err) = fs::remove_file(&tmp) {
            if cleanup_err.kind() != io::ErrorKind::NotFound {
                eprintln!(
                    "[storage] Failed to remove temporary file {}: {}",
                    tmp.display(),
                    cleanup_err
                );
            }
        }
    }

    result
}

pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}
