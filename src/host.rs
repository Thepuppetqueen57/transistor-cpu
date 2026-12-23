//! Copying files between the CPU's disk and files on the host computer.
//!
//! The `host` instruction (`host rd, rn`) passes a control block in RAM, at
//! the address held in rn. Its words are:
//!   0  operation: SIZE, IMPORT or EXPORT
//!   1  disk address, in bytes
//!   2  length in bytes: given for IMPORT and EXPORT, filled in by SIZE
//!   3  RAM address of the host file name: one character per word, 0 ends it
//!
//! rd gets 0 when the copy worked. Otherwise it gets 1 and the reason is
//! printed. The host file name is used as typed: a relative name starts in the
//! folder the emulator was started from, and surrounding quotes are removed.
//! Works the same on macOS, Linux and Windows.

use crate::devices::{Disk, Ram};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Ask for the size of a host file, and write it into word 2.
pub const SIZE: u128 = 0;
/// Copy a host file onto the disk.
pub const IMPORT: u128 = 1;
/// Copy a disk file out to the host.
pub const EXPORT: u128 = 2;

/// Longest host file name, in characters.
const MAX_PATH: u64 = 4096;
/// How much is copied at a time.
const CHUNK: usize = 64 << 10;

/// Carry out the control block at `block`. An error is a message for the user.
pub fn run(ram: &mut Ram, disk: Option<&mut Disk>, block: u64) -> Result<(), String> {
    let operation = ram.read(block);
    let disk_address = u64::try_from(ram.read(block + 1)).unwrap_or(u64::MAX);
    let length = u64::try_from(ram.read(block + 2)).unwrap_or(u64::MAX);
    let name_at = u64::try_from(ram.read(block + 3)).unwrap_or(u64::MAX);
    let path = host_path(ram, name_at)?;
    match operation {
        SIZE => {
            let size = file_size(&path)?;
            ram.write(block + 2, size as u128);
            Ok(())
        }
        IMPORT => import(disk, &path, disk_address, length),
        EXPORT => export(disk, &path, disk_address, length),
        _ => Err("unknown host operation".into()),
    }
}

/// Read the host file name stored from `start` on, one character per word.
fn host_path(ram: &Ram, start: u64) -> Result<PathBuf, String> {
    let mut bytes = Vec::new();
    loop {
        let value = ram.read(start + bytes.len() as u64);
        if value == 0 {
            break;
        }
        if bytes.len() as u64 == MAX_PATH {
            return Err("the host file name is too long".into());
        }
        bytes.push(value as u8);
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim();
    let text = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text).trim();
    if text.is_empty() {
        return Err("no host file name was given".into());
    }
    Ok(PathBuf::from(text))
}

fn describe(path: &Path, error: std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn file_size(path: &Path) -> Result<u64, String> {
    let info = std::fs::metadata(path).map_err(|e| describe(path, e))?;
    if !info.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    Ok(info.len())
}

/// Does the disk have `length` bytes from `at` on?
fn on_disk(disk: &Disk, at: u64, length: u64) -> bool {
    at.checked_add(length).is_some_and(|end| end <= disk.size())
}

fn import(disk: Option<&mut Disk>, path: &Path, at: u64, length: u64) -> Result<(), String> {
    let disk = disk.ok_or("there is no disk")?;
    if !on_disk(disk, at, length) {
        return Err("the file does not fit on the disk".into());
    }
    let mut file = File::open(path).map_err(|e| describe(path, e))?;
    let changed = || format!("{} changed size while it was being copied", path.display());
    let mut buffer = vec![0u8; CHUNK];
    let (mut position, mut copied) = (at, 0u64);
    loop {
        let n = file.read(&mut buffer).map_err(|e| describe(path, e))?;
        if n == 0 {
            break;
        }
        copied += n as u64;
        if copied > length {
            return Err(changed());
        }
        disk.write(position, &buffer[..n]);
        position += n as u64;
    }
    if copied != length {
        return Err(changed());
    }
    Ok(())
}

fn export(disk: Option<&mut Disk>, path: &Path, at: u64, length: u64) -> Result<(), String> {
    let disk = disk.ok_or("there is no disk")?;
    if !on_disk(disk, at, length) {
        return Err("the file is not on the disk".into());
    }
    // an existing host file of this name is replaced, as COPY does on the disk
    let mut file = File::create(path).map_err(|e| describe(path, e))?;
    let mut buffer = vec![0u8; CHUNK];
    let (mut position, mut left) = (at, length);
    while left > 0 {
        let n = left.min(CHUNK as u64) as usize;
        disk.read(position, &mut buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|e| describe(path, e))?;
        position += n as u64;
        left -= n as u64;
    }
    file.flush().map_err(|e| describe(path, e))
}