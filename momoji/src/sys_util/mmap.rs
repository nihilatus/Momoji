use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::path::Path;
use std::ptr::NonNull;

pub(crate) fn validate_mmap_len(file_len: u64) -> io::Result<usize> {
    let len = usize::try_from(file_len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds platform address space",
        )
    })?;
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty file"));
    }
    if len > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds slice maximum",
        ));
    }
    Ok(len)
}

/// Backing storage that can either be a zero-copy `mmap` file mapping or an owned `Vec<u8>` (for tests).
pub enum ByteBacking {
    #[cfg(test)]
    Owned(Vec<u8>),
    Mmap {
        ptr: NonNull<u8>,
        len: usize,
    },
}

// SAFETY: `ByteBacking::Mmap` maps a private read-only (`PROT_READ | MAP_PRIVATE`) region whose
// backing memory is never mutated through `ptr` and remains valid until `Drop` calls `munmap`.
unsafe impl Send for ByteBacking {}
// SAFETY: Concurrent readers only borrow `&[u8]` over an immutable read-only mapping (`PROT_READ`).
unsafe impl Sync for ByteBacking {}

impl ByteBacking {
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = validate_mmap_len(file.metadata()?.len())?;
        let fd = file.as_fd();
        // SAFETY: `fd` refers to a live open file, `len` is non-zero and validated within `isize::MAX`,
        // `MAP_PRIVATE | PROT_READ` requests a read-only mapping, and offset 0 is page-aligned.
        let raw_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd.as_raw_fd(),
                0,
            )
        };
        if raw_ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(raw_ptr.cast::<u8>()) else {
            // SAFETY: `raw_ptr` came from a successful `libc::mmap` call with length `len`.
            unsafe { libc::munmap(raw_ptr, len) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mmap returned null pointer",
            ));
        };
        Ok(ByteBacking::Mmap { ptr, len })
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(test)]
            ByteBacking::Owned(v) => v.as_slice(),
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` is non-null, points to a live read-only `mmap` of `*len` bytes
                // (validated <= `isize::MAX`), and is unmapped only in `Drop` after borrows end.
                unsafe { std::slice::from_raw_parts(ptr.as_ptr(), *len) }
            }
        }
    }
}

impl Drop for ByteBacking {
    fn drop(&mut self) {
        match self {
            #[cfg(test)]
            ByteBacking::Owned(_) => {}
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` and `*len` come directly from the matching `libc::mmap` call,
                // and `Drop` executes once when the `ByteBacking` is destroyed.
                unsafe {
                    libc::munmap(ptr.as_ptr().cast(), *len);
                }
            }
        }
    }
}
