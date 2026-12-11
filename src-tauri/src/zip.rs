//! Port of `src/lib/zip.ts`: just enough of the ZIP format to pull one named
//! file out of an archive.
//!
//! Read through a file handle rather than into memory: one of the archives this
//! has to open is about two hundred megabytes, and only a few of those bytes
//! are wanted.

use flate2::read::DeflateDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

const END_OF_CENTRAL_DIRECTORY: u32 = 0x0605_4b50;
const CENTRAL_FILE_HEADER: u32 = 0x0201_4b50;
const LOCAL_FILE_HEADER: u32 = 0x0403_4b50;

/// The comment at the end can be 64 KiB, and the record itself is 22 bytes.
const TAIL: u64 = 66 * 1024;

/// A size or offset of all-ones means the real value lives in a ZIP64 field.
const ZIP64_SENTINEL: u32 = 0xffff_ffff;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;

/// Half of what this reader has to get right is refusing an archive it cannot
/// read rather than returning something plausible, so each refusal is its own
/// variant and each message is the one the TypeScript prints.
#[derive(Debug)]
pub enum ZipError {
    EndedEarly { position: u64 },
    NotAZip,
    Zip64Archive,
    Zip64Entry,
    NoLocalHeader { name: String },
    UnsupportedMethod { method: u16 },
    Io(std::io::Error),
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZipError::EndedEarly { position } => {
                write!(out, "the archive ended early at byte {position}")
            }
            ZipError::NotAZip => write!(out, "this is not a zip archive"),
            ZipError::Zip64Archive => write!(out, "zip64 archives are not supported"),
            ZipError::Zip64Entry => write!(out, "zip64 entries are not supported"),
            ZipError::NoLocalHeader { name } => write!(out, "no local header for {name}"),
            ZipError::UnsupportedMethod { method } => {
                write!(out, "unsupported compression method {method}")
            }
            ZipError::Io(error) => write!(out, "{error}"),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<std::io::Error> for ZipError {
    fn from(error: std::io::Error) -> Self {
        ZipError::Io(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub compressed_size: u32,
    pub local_header_offset: u32,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Node does one positional read and calls a short answer the end of the
/// archive. `read_exact` keeps going until the buffer is full, which comes to
/// the same thing on a regular file and is the better answer anywhere else.
/// The reported position is where the read started, as the TypeScript reports.
fn read_at(file: &mut File, length: usize, position: u64) -> Result<Vec<u8>, ZipError> {
    file.seek(SeekFrom::Start(position))?;
    let mut buffer = vec![0u8; length];
    match file.read_exact(&mut buffer) {
        Ok(()) => Ok(buffer),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
            Err(ZipError::EndedEarly { position })
        }
        Err(error) => Err(ZipError::Io(error)),
    }
}

/// Every entry in the central directory, which is the archive's own index.
pub fn list_zip(file: &mut File) -> Result<Vec<ZipEntry>, ZipError> {
    let size = file.metadata()?.len();
    let tail_length = size.min(TAIL);
    let tail = read_at(file, tail_length as usize, size - tail_length)?;

    // Walked backwards because an archive comment of up to 64 KiB can sit
    // after the record.
    let mut found = None;
    if tail.len() >= 22 {
        for at in (0..=tail.len() - 22).rev() {
            if u32_at(&tail, at) == END_OF_CENTRAL_DIRECTORY {
                found = Some(at);
                break;
            }
        }
    }
    let end = found.ok_or(ZipError::NotAZip)?;

    let count = u16_at(&tail, end + 10);
    let directory_size = u32_at(&tail, end + 12);
    let directory_offset = u32_at(&tail, end + 16);
    if directory_offset == ZIP64_SENTINEL {
        return Err(ZipError::Zip64Archive);
    }

    let directory = read_at(file, directory_size as usize, directory_offset as u64)?;
    let mut entries = Vec::new();
    let mut at = 0usize;
    for _ in 0..count {
        if at + 46 > directory.len() {
            break;
        }
        if u32_at(&directory, at) != CENTRAL_FILE_HEADER {
            break;
        }

        let method = u16_at(&directory, at + 10);
        let compressed_size = u32_at(&directory, at + 20);
        let name_length = u16_at(&directory, at + 28) as usize;
        let extra_length = u16_at(&directory, at + 30) as usize;
        let comment_length = u16_at(&directory, at + 32) as usize;
        let local_header_offset = u32_at(&directory, at + 42);

        // A declared name length can run past the record. Node's `toString`
        // clamps to the buffer and returns what is there; slicing in Rust
        // would panic, so the clamp is explicit. Lossy for the same reason:
        // one unreadable name should not abandon the whole listing.
        let from = at + 46;
        let to = (from + name_length).min(directory.len());
        let name = String::from_utf8_lossy(&directory[from..to]).into_owned();

        entries.push(ZipEntry {
            name,
            method,
            compressed_size,
            local_header_offset,
        });
        at += 46 + name_length + extra_length + comment_length;
    }
    Ok(entries)
}

/// Writes one entry's bytes to `destination`.
///
/// The central directory's name and extra lengths describe the directory's own
/// record, not the local one, so the local header has to be read for its own
/// lengths before the data can be located. Getting this wrong yields a file
/// offset by a few dozen bytes, which inflate then rejects for reasons that
/// look nothing like the actual mistake.
pub fn extract_zip_entry(
    file: &mut File,
    entry: &ZipEntry,
    destination: &Path,
) -> Result<(), ZipError> {
    let header = read_at(file, 30, entry.local_header_offset as u64)?;
    if u32_at(&header, 0) != LOCAL_FILE_HEADER {
        return Err(ZipError::NoLocalHeader {
            name: entry.name.clone(),
        });
    }
    let name_length = u16_at(&header, 26) as u64;
    let extra_length = u16_at(&header, 28) as u64;
    let start = entry.local_header_offset as u64 + 30 + name_length + extra_length;

    if entry.compressed_size == ZIP64_SENTINEL {
        return Err(ZipError::Zip64Entry);
    }
    let raw = read_at(file, entry.compressed_size as usize, start)?;

    let bytes = match entry.method {
        STORED => raw,
        DEFLATED => {
            let mut inflated = Vec::new();
            DeflateDecoder::new(raw.as_slice()).read_to_end(&mut inflated)?;
            inflated
        }
        method => return Err(ZipError::UnsupportedMethod { method }),
    };

    std::fs::write(destination, bytes)?;
    Ok(())
}

/// The sha256 of a file, as the lowercase hex these checksum files use.
pub fn sha256_file(path: &Path) -> Result<String, std::io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
