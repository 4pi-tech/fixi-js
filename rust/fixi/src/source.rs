//! Random-access byte sources (spec 7, part 2): a document opened with
//! [`crate::Document::open`] reads the headers block by block and, later,
//! only the bytes each read needs, instead of holding the whole file.

use crate::error::Error;

/// Bytes that can be read at any offset.
///
/// `read_at` must fill `buf` entirely or fail. `prepare` announces, before
/// an operation, every range it is about to read; a source that fetches
/// asynchronously (the WASM binding) uses it to ask for all of them at once.
pub trait ByteSource: Send + Sync {
    /// Total size in bytes.
    fn len(&self) -> u64;

    /// Whether the source is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads `buf.len()` bytes starting at `offset`.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error>;

    /// The ranges (`start..end`) an operation is about to read. The default
    /// does nothing.
    fn prepare(&self, ranges: &[(u64, u64)]) -> Result<(), Error> {
        let _ = ranges;
        Ok(())
    }
}

fn out_of_range(offset: u64, len: usize, total: u64) -> Error {
    Error::Source {
        reason: format!(
            "read of {} bytes at offset {} is past the end ({} bytes)",
            len, offset, total
        ),
    }
}

impl ByteSource for Vec<u8> {
    fn len(&self) -> u64 {
        self.as_slice().len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let start = usize::try_from(offset).map_err(|_| out_of_range(offset, buf.len(), self.len() as u64))?;
        let src = start
            .checked_add(buf.len())
            .and_then(|end| self.get(start..end))
            .ok_or_else(|| out_of_range(offset, buf.len(), self.len() as u64))?;
        buf.copy_from_slice(src);
        Ok(())
    }
}

/// A file on disk, read with positioned reads (native targets only).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct FileSource {
    file: std::sync::Mutex<std::fs::File>,
    len: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSource {
    /// Opens `path` for reading.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, Error> {
        let io = |e: std::io::Error| Error::Source { reason: e.to_string() };
        let file = std::fs::File::open(path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        Ok(Self {
            file: std::sync::Mutex::new(file),
            len,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        use std::io::{Read, Seek, SeekFrom};
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(out_of_range(offset, buf.len(), self.len));
        }
        let mut file = self.file.lock().map_err(|_| Error::Source {
            reason: "file lock poisoned".into(),
        })?;
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.read_exact(buf))
            .map_err(|e| Error::Source { reason: e.to_string() })
    }
}

impl<T: ByteSource + ?Sized> ByteSource for std::sync::Arc<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        (**self).read_at(offset, buf)
    }

    fn prepare(&self, ranges: &[(u64, u64)]) -> Result<(), Error> {
        (**self).prepare(ranges)
    }
}

/// Reads `start..end` of a source into a new buffer.
pub(crate) fn read_range(source: &dyn ByteSource, start: u64, end: u64) -> Result<Vec<u8>, Error> {
    let len = usize::try_from(end.saturating_sub(start)).map_err(|_| Error::Source {
        reason: format!("range {}..{} is too large", start, end),
    })?;
    let mut buf = vec![0u8; len];
    source.read_at(start, &mut buf)?;
    Ok(buf)
}

/// A source whose bytes arrive from outside, range by range: the
/// asynchronous pre-fetch design of the WASM binding (spec 7, part 2), where
/// JavaScript reads a `Blob` asynchronously and Rust works synchronously.
///
/// An operation that needs bytes not supplied yet fails with
/// [`Error::Source`] and records what is missing ([`Prefetched::take_missing`]):
/// thanks to [`ByteSource::prepare`], every range of the operation at once.
/// The caller fetches them, [`Prefetched::supply`]s them and runs the
/// operation again. [`Prefetched::clear`] drops what is held.
#[derive(Debug, Default)]
pub struct Prefetched {
    len: u64,
    state: std::sync::Mutex<PrefetchState>,
}

#[derive(Debug, Default)]
struct PrefetchState {
    /// Sorted, non-overlapping, non-adjacent `(start, bytes)`.
    loaded: Vec<(u64, Vec<u8>)>,
    missing: Vec<(u64, u64)>,
}

impl PrefetchState {
    /// Parts of `start..end` not loaded.
    fn gaps(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut at = start;
        for (s, bytes) in &self.loaded {
            let e = s + bytes.len() as u64;
            if e <= at {
                continue;
            }
            if *s >= end {
                break;
            }
            if *s > at {
                out.push((at, (*s).min(end)));
            }
            at = at.max(e);
            if at >= end {
                break;
            }
        }
        if at < end {
            out.push((at, end));
        }
        out
    }

    fn need(&mut self, gaps: Vec<(u64, u64)>) -> Error {
        let n = gaps.len();
        for g in gaps {
            if !self.missing.contains(&g) {
                self.missing.push(g);
            }
        }
        Error::Source {
            reason: format!("{} byte range(s) not loaded yet", n),
        }
    }
}

impl Prefetched {
    /// An empty source of `len` bytes.
    pub fn new(len: u64) -> Self {
        Self {
            len,
            state: Default::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, PrefetchState> {
        // A panic while holding the lock leaves plain data behind: usable.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds the bytes at `offset` (merged with what is held).
    pub fn supply(&self, offset: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut st = self.state();
        let (mut start, mut end) = (offset, offset + bytes.len() as u64);
        // Pieces touching [start, end) are merged into one.
        let mut merged: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut keep: Vec<(u64, Vec<u8>)> = Vec::new();
        for piece in std::mem::take(&mut st.loaded) {
            let e = piece.0 + piece.1.len() as u64;
            if e < start || piece.0 > end {
                keep.push(piece);
            } else {
                start = start.min(piece.0);
                end = end.max(e);
                merged.push(piece);
            }
        }
        let mut buf = vec![0u8; (end - start) as usize];
        for (s, b) in &merged {
            let at = (s - start) as usize;
            buf[at..at + b.len()].copy_from_slice(b);
        }
        let at = (offset - start) as usize;
        buf[at..at + bytes.len()].copy_from_slice(bytes);
        keep.push((start, buf));
        keep.sort_by_key(|p| p.0);
        st.loaded = keep;
        st.missing.retain(|&(s, e)| !(s >= start && e <= end));
    }

    /// The ranges the last operations needed and did not have (each once),
    /// emptied by this call.
    pub fn take_missing(&self) -> Vec<(u64, u64)> {
        let mut m = std::mem::take(&mut self.state().missing);
        m.sort_unstable();
        m
    }

    /// Drops every supplied byte.
    pub fn clear(&self) {
        let mut st = self.state();
        st.loaded.clear();
        st.missing.clear();
    }

    /// Bytes held.
    pub fn held(&self) -> usize {
        self.state().loaded.iter().map(|(_, b)| b.len()).sum()
    }
}

impl ByteSource for Prefetched {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| out_of_range(offset, buf.len(), self.len))?;
        if buf.is_empty() {
            return Ok(());
        }
        let mut st = self.state();
        let gaps = st.gaps(offset, end);
        if !gaps.is_empty() {
            return Err(st.need(gaps));
        }
        // Merged pieces: one piece holds the whole range.
        let (s, bytes) = st
            .loaded
            .iter()
            .find(|(s, b)| *s <= offset && s + b.len() as u64 >= end)
            .expect("no gap, so one merged piece covers the range");
        let at = (offset - s) as usize;
        buf.copy_from_slice(&bytes[at..at + buf.len()]);
        Ok(())
    }

    fn prepare(&self, ranges: &[(u64, u64)]) -> Result<(), Error> {
        let mut st = self.state();
        let gaps: Vec<(u64, u64)> = ranges
            .iter()
            .flat_map(|&(s, e)| st.gaps(s.min(self.len), e.min(self.len)))
            .collect();
        if gaps.is_empty() {
            Ok(())
        } else {
            Err(st.need(gaps))
        }
    }
}
