//! Opens configuration files, which decide what is safe and so must be safe themselves.

#![forbid(unsafe_code)]

use crate::sys;
use std::{
    fs::OpenOptions,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

/// Who can have written a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Author {
    /// Only the user. It may be a link, as many people keep their configuration elsewhere, but
    /// nobody else may be able to change it.
    User,
    /// Anybody, because it came with a repository. It must be a small regular file, not a link.
    Anybody,
}

const MAX_OWN: u64 = 1024 * 1024;
const MAX_FOREIGN: u64 = 64 * 1024;

/// Reads a configuration file. `None` if there is none.
///
/// # Errors
///
/// Says why, if the file cannot be read or must not be trusted.
pub fn read_config(path: &Path, author: Author) -> Result<Option<String>, String> {
    // Whatever it is, never wait for a pipe to be written to.
    let (flags, limit) = match author {
        Author::User => (sys::O_NONBLOCK, MAX_OWN),
        Author::Anybody => (sys::O_NONBLOCK | sys::O_NOFOLLOW, MAX_FOREIGN),
    };
    let opened = OpenOptions::new().read(true).custom_flags(flags).open(path);
    let file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err("is a symbolic link, which could lead anywhere".into());
        }
        Err(e) => return Err(format!("cannot be opened: {e}")),
    };
    // The open file, not the path: that could be another file by now.
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("is not a regular file".into());
    }
    if author == Author::User {
        if meta.uid() != sys::user_id() && meta.uid() != 0 {
            return Err("belongs to another user".into());
        }
        if meta.mode() & 0o022 != 0 {
            return Err("can be changed by other users. Fix that with: chmod go-w".into());
        }
    }
    let mut bytes = Vec::new();
    let read = file.take(limit + 1).read_to_end(&mut bytes);
    read.map_err(|e| format!("cannot be read: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("is larger than {} KiB", limit / 1024));
    }
    let text = String::from_utf8(bytes);
    text.map(Some).map_err(|_| "is not valid UTF-8".into())
}
