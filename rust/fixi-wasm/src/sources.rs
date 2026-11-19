//! Lazy documents (spec 7, part 2): JavaScript reads a `Blob` (or any
//! random-access reader) asynchronously, Rust works synchronously on the
//! byte ranges it was given.
//!
//! `fixi_source_new(len)` → source; `fixi_doc_open_source(source)` →
//! document. Any later call on that document (summary, header, image,
//! table) that needs bytes not supplied yet fails with the error code
//! `"source"`; `fixi_source_missing(source)` then lists every range the
//! call needs, JavaScript fetches them, `fixi_source_supply`s them and
//! makes the call again. `fixi_source_clear` drops the supplied bytes
//! (table data, once read, stay in the document).

use std::cell::RefCell;
use std::sync::Arc;

use fixi::{Compliance, Document, ParseOptions, Prefetched};
use serde_json::json;

use super::{clear, fail, fail_fixi, json_buf, Table, DOCS, ERR_INVALID_ARGUMENT, ERR_INVALID_HANDLE};

thread_local! {
    static SOURCES: RefCell<Table<Arc<Prefetched>>> = const { RefCell::new(Table::new()) };
}

fn source(handle: i32) -> Option<Arc<Prefetched>> {
    SOURCES.with(|t| t.borrow().get(handle).cloned())
}

/// A source of `len` bytes (a whole number below 2^53), nothing supplied.
#[no_mangle]
pub extern "C" fn fixi_source_new(len: f64) -> i32 {
    if !(len.is_finite() && len >= 0.0 && len.fract() == 0.0 && len < 9_007_199_254_740_992.0) {
        return ERR_INVALID_ARGUMENT;
    }
    SOURCES.with(|t| t.borrow_mut().insert(Arc::new(Prefetched::new(len as u64))))
}

/// Supplies `len` bytes at `ptr` as the source's bytes at `offset` (copied;
/// the caller frees `ptr`). Returns 0.
#[no_mangle]
pub extern "C" fn fixi_source_supply(handle: i32, offset: f64, ptr: *const u8, len: usize) -> i32 {
    let Some(src) = source(handle) else {
        return ERR_INVALID_HANDLE;
    };
    if !(offset.is_finite() && offset >= 0.0 && offset.fract() == 0.0) || (ptr.is_null() && len > 0) {
        return ERR_INVALID_ARGUMENT;
    }
    if len > 0 {
        // SAFETY: the caller wrote `len` bytes at `ptr` in this module's memory.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        src.supply(offset as u64, bytes);
    }
    0
}

/// The ranges the last calls needed and did not have, as a JSON buffer
/// `[[start, end], ...]` (emptied by this call).
#[no_mangle]
pub extern "C" fn fixi_source_missing(handle: i32) -> i32 {
    match source(handle) {
        Some(src) => {
            let ranges: Vec<[u64; 2]> = src.take_missing().into_iter().map(|(s, e)| [s, e]).collect();
            json_buf(&json!(ranges))
        }
        None => ERR_INVALID_HANDLE,
    }
}

/// Drops the supplied bytes. Returns the number of bytes that were held,
/// or an error code.
#[no_mangle]
pub extern "C" fn fixi_source_clear(handle: i32) -> f64 {
    match source(handle) {
        Some(src) => {
            let held = src.held();
            src.clear();
            held as f64
        }
        None => ERR_INVALID_HANDLE as f64,
    }
}

/// Frees a source (documents opened on it keep their own reference).
#[no_mangle]
pub extern "C" fn fixi_source_free(handle: i32) -> i32 {
    match SOURCES.with(|t| t.borrow_mut().remove(handle)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

/// Opens a document on a source: headers are read block by block, data
/// units skipped. Flags as for `fixi_doc_open` (bit 0: strict). Fails with
/// code `"source"` until the header blocks are supplied.
#[no_mangle]
pub extern "C" fn fixi_doc_open_source(handle: i32, flags: u32, err_out: *mut u32) -> i32 {
    clear(err_out);
    let Some(src) = source(handle) else {
        return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown source handle {}", handle));
    };
    let compliance = if flags & 1 != 0 {
        Compliance::Strict
    } else {
        Compliance::Compat
    };
    match Document::open(src, &ParseOptions::new(compliance)) {
        Ok(doc) => DOCS.with(|t| t.borrow_mut().insert(doc)),
        Err(error) => fail_fixi(err_out, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixi_buf_free, fixi_buf_len, fixi_buf_ptr, fixi_doc_close, fixi_doc_summary};

    fn take(buf: i32) -> serde_json::Value {
        assert!(buf > 0, "{buf}");
        let bytes = unsafe { std::slice::from_raw_parts(fixi_buf_ptr(buf), fixi_buf_len(buf)) }.to_vec();
        fixi_buf_free(buf);
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn open_through_the_missing_ranges_protocol() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/data/fits/WFPC2ASSNu5780205bx.fits");
        let file = std::fs::read(path).unwrap();
        let src = fixi_source_new(file.len() as f64);
        assert!(src > 0);
        let mut err = 0u32;
        let mut rounds = 0;
        let doc = loop {
            rounds += 1;
            let doc = fixi_doc_open_source(src, 1, &mut err);
            if doc > 0 {
                break doc;
            }
            let ranges = take(fixi_source_missing(src));
            let ranges = ranges.as_array().unwrap();
            assert!(!ranges.is_empty(), "failed without missing ranges");
            for r in ranges {
                let (s, e) = (r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize);
                assert_eq!(fixi_source_supply(src, s as f64, file[s..e].as_ptr(), e - s), 0);
            }
            assert!(rounds < 10);
        };
        let summary = take(fixi_doc_summary(doc));
        let memory = Document::from_bytes(file.clone(), &ParseOptions::default()).unwrap();
        assert_eq!(summary["hdus"].as_array().unwrap().len(), memory.hdus().len());
        assert!(rounds <= memory.hdus().len() + 2, "{rounds} rounds");
        assert!(fixi_source_clear(src) > 0.0);
        assert_eq!(fixi_source_free(src), 0);
        assert_eq!(fixi_doc_close(doc), 0);
        assert_eq!(fixi_source_new(-1.0), ERR_INVALID_ARGUMENT);
        assert_eq!(fixi_source_supply(9999, 0.0, std::ptr::null(), 0), ERR_INVALID_HANDLE);
    }
}
