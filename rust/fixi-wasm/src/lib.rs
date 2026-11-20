//! WASM binding of the `fixi` crate.
//!
//! A hand-written C ABI over handles. A file is handed over once
//! (`fixi_doc_open`), kept in WASM memory and queried many times. Every
//! result lives in a handle table until the caller frees it; there is no
//! "last result" global. All `unsafe` and all JSON live here.
//!
//! Conventions: functions return `i32`; `> 0` is a handle, `0` success
//! without a handle, `< 0` an error code (see `ERR_*`). Functions taking
//! `err_out` store there the handle of a buffer holding the error as JSON
//! `{"code", "message"}` (0 when there is none).
//!
//! Handles are never reused within a session: a stale handle is an error,
//! never another object.

// Every exported function is a C ABI entry point called from JavaScript
// with pointers into this module's memory; they cannot be `unsafe fn`, and
// each dereference carries its own SAFETY comment.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::cell::RefCell;
use std::collections::BTreeMap;

use fixi::{
    Card, CardKind, CfaPattern, Compliance, Debayer, Document, Error, Format, Hdu, Header, Image, OutputType, ParseOptions, PixelData,
    ReadOptions, Region, StarMetrics, StarMetricsOptions, Value, Warning, ZscaleOptions,
};
use serde::Serialize;
use serde_json::{json, Map, Value as Json};

/// Version of the binding, reported as `api_version`.
pub const API_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Unknown, already freed, or wrong-kind handle.
pub const ERR_INVALID_HANDLE: i32 = -1;
/// Null pointer, empty or misaligned buffer, unparsable options.
pub const ERR_INVALID_ARGUMENT: i32 = -2;
/// The library returned an error; details in the `err_out` buffer.
pub const ERR_FIXI: i32 = -3;
/// The handle space is exhausted.
pub const ERR_TOO_MANY_HANDLES: i32 = -4;

struct Table<T> {
    next: u32,
    items: BTreeMap<u32, T>,
}

impl<T> Table<T> {
    const fn new() -> Self {
        Self {
            next: 1,
            items: BTreeMap::new(),
        }
    }
}

impl<T> Table<T> {
    fn insert(&mut self, item: T) -> i32 {
        let id = self.next;
        if id > i32::MAX as u32 {
            return ERR_TOO_MANY_HANDLES;
        }
        self.next += 1;
        self.items.insert(id, item);
        id as i32
    }

    fn get(&self, handle: i32) -> Option<&T> {
        u32::try_from(handle)
            .ok()
            .and_then(|id| self.items.get(&id))
    }

    fn get_mut(&mut self, handle: i32) -> Option<&mut T> {
        u32::try_from(handle)
            .ok()
            .and_then(|id| self.items.get_mut(&id))
    }

    fn remove(&mut self, handle: i32) -> Option<T> {
        u32::try_from(handle)
            .ok()
            .and_then(|id| self.items.remove(&id))
    }
}

thread_local! {
    static DOCS: RefCell<Table<Document>> = const { RefCell::new(Table::new()) };
    static IMAGES: RefCell<Table<Image>> = const { RefCell::new(Table::new()) };
    static BUFS: RefCell<Table<Vec<u8>>> = const { RefCell::new(Table::new()) };
    static BLOBS: RefCell<Table<Blob>> = const { RefCell::new(Table::new()) };
}

/// A result with JSON metadata and a binary payload (a table column, a
/// binned image).
struct Blob {
    meta: Vec<u8>,
    data: Vec<u8>,
}

fn new_blob(meta: &Json, data: Vec<u8>) -> i32 {
    let meta = meta.to_string().into_bytes();
    BLOBS.with(|t| t.borrow_mut().insert(Blob { meta, data }))
}

/// A blob's metadata, as a JSON buffer.
#[no_mangle]
pub extern "C" fn fixi_blob_meta(blob: i32) -> i32 {
    match BLOBS.with(|t| t.borrow().get(blob).map(|b| b.meta.clone())) {
        Some(meta) => new_buf(meta),
        None => ERR_INVALID_HANDLE,
    }
}

/// Pointer to a blob's payload (unaligned: copy it out byte-wise); null
/// for an invalid or empty blob.
#[no_mangle]
pub extern "C" fn fixi_blob_data_ptr(blob: i32) -> *const u8 {
    BLOBS.with(|t| {
        t.borrow()
            .get(blob)
            .filter(|b| !b.data.is_empty())
            .map_or(std::ptr::null(), |b| b.data.as_ptr())
    })
}

/// Size of a blob's payload in bytes; 0 for an invalid handle.
#[no_mangle]
pub extern "C" fn fixi_blob_data_bytes(blob: i32) -> usize {
    BLOBS.with(|t| t.borrow().get(blob).map_or(0, |b| b.data.len()))
}

/// Frees a blob.
#[no_mangle]
pub extern "C" fn fixi_blob_free(blob: i32) -> i32 {
    match BLOBS.with(|t| t.borrow_mut().remove(blob)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

mod tables;
mod sources;
mod write;
mod edits;

fn new_buf(bytes: Vec<u8>) -> i32 {
    BUFS.with(|t| t.borrow_mut().insert(bytes))
}

fn json_buf(value: &impl Serialize) -> i32 {
    match serde_json::to_vec(value) {
        Ok(bytes) => new_buf(bytes),
        Err(_) => ERR_INVALID_ARGUMENT,
    }
}

/// Stores an error buffer in `err_out` (if non-null) and returns `code`.
fn fail(err_out: *mut u32, code: i32, error_code: &str, message: String) -> i32 {
    if !err_out.is_null() {
        let buf = new_buf(
            json!({ "code": error_code, "message": message })
                .to_string()
                .into_bytes(),
        );
        // SAFETY: the caller passes either null or a pointer to 4 writable
        // bytes it allocated in this module's memory.
        unsafe { err_out.write_unaligned(buf.max(0) as u32) };
    }
    code
}

fn fail_fixi(err_out: *mut u32, error: Error) -> i32 {
    fail(err_out, ERR_FIXI, error.code(), error.to_string())
}

fn clear(err_out: *mut u32) {
    if !err_out.is_null() {
        // SAFETY: see `fail`.
        unsafe { err_out.write_unaligned(0) };
    }
}

// ---------------------------------------------------------------- memory

#[no_mangle]
pub extern "C" fn fixi_version_ptr() -> *const u8 {
    API_VERSION.as_ptr()
}

#[no_mangle]
pub extern "C" fn fixi_version_len() -> usize {
    API_VERSION.len()
}

/// Allocates `len` bytes (capacity exactly `len`) for the caller to fill.
#[no_mangle]
pub extern "C" fn fixi_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len);
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Frees a `fixi_alloc` block that was not handed over to `fixi_doc_open`.
#[no_mangle]
pub extern "C" fn fixi_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` / `len` come from `fixi_alloc(len)`, which allocates a
    // Vec<u8> of capacity `len`.
    unsafe {
        drop(Vec::from_raw_parts(ptr, len, len));
    }
}

// ------------------------------------------------------------- documents

/// Opens a document from `len` bytes at `ptr`, allocated with
/// `fixi_alloc(len)`. Ownership passes to the document whatever the
/// outcome: the caller must not free `ptr` afterwards. `flags` bit 0: strict.
#[no_mangle]
pub extern "C" fn fixi_doc_open(ptr: *mut u8, len: usize, flags: u32, err_out: *mut u32) -> i32 {
    clear(err_out);
    if ptr.is_null() || len == 0 {
        return fail(
            err_out,
            ERR_INVALID_ARGUMENT,
            "invalid_argument",
            "input buffer is empty".to_string(),
        );
    }
    // SAFETY: as for `fixi_dealloc`; the Vec now owns the block, no copy.
    let bytes = unsafe { Vec::from_raw_parts(ptr, len, len) };
    let compliance = if flags & 1 != 0 {
        Compliance::Strict
    } else {
        Compliance::Compat
    };
    match Document::from_bytes(bytes, &ParseOptions::new(compliance)) {
        Ok(doc) => DOCS.with(|t| t.borrow_mut().insert(doc)),
        Err(error) => fail_fixi(err_out, error),
    }
}

/// Closes a document and frees its bytes.
#[no_mangle]
pub extern "C" fn fixi_doc_close(doc: i32) -> i32 {
    match DOCS.with(|t| t.borrow_mut().remove(doc)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

/// Summary of all HDUs, as a JSON buffer.
#[no_mangle]
pub extern "C" fn fixi_doc_summary(doc: i32) -> i32 {
    DOCS.with(|t| match t.borrow().get(doc) {
        Some(doc) => json_buf(&summary_json(doc)),
        None => ERR_INVALID_HANDLE,
    })
}

/// Decodes the image of HDU `index`. `opts` is a JSON object (may be empty
/// or `len` 0); unknown fields are ignored.
#[no_mangle]
pub extern "C" fn fixi_doc_read_image(
    doc: i32,
    index: usize,
    opts_ptr: *const u8,
    opts_len: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    if opts_len > 0 {
        if opts_ptr.is_null() {
            return fail(
                err_out,
                ERR_INVALID_ARGUMENT,
                "invalid_argument",
                "options pointer is null".to_string(),
            );
        }
    }
    let mut request = ImageRequest {
        options: ReadOptions::default(),
        thumbnail: None,
    };
    if opts_len > 0 {
        // SAFETY: the caller wrote `opts_len` bytes at `opts_ptr`.
        let raw = unsafe { std::slice::from_raw_parts(opts_ptr, opts_len) };
        match read_options(raw) {
            Ok(parsed) => request = parsed,
            Err(message) => {
                return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message)
            }
        }
    }
    let result = DOCS.with(|t| {
        t.borrow().get(doc).map(|doc| match request.thumbnail {
            Some(side) => doc.read_thumbnail_as(index, side, request.options.output),
            None => doc.read_image(index, &request.options),
        })
    });
    match result {
        None => fail(
            err_out,
            ERR_INVALID_HANDLE,
            "invalid_handle",
            format!("unknown document handle {}", doc),
        ),
        Some(Err(error)) => fail_fixi(err_out, error),
        Some(Ok(image)) => IMAGES.with(|t| t.borrow_mut().insert(image)),
    }
}

/// Image read options, from the JSON of `fixi_doc_read_image`:
/// `{"output": "f32" | "f64" | "native", "region": {"start": [..], "end":
/// [..]}, "stride": [..], "thumbnail": max_side}`. In `end`, `null` means
/// "to the end of the axis". Unknown fields are ignored.
struct ImageRequest {
    options: ReadOptions,
    thumbnail: Option<usize>,
}

fn read_options(raw: &[u8]) -> Result<ImageRequest, String> {
    let map: Map<String, Json> =
        serde_json::from_slice(raw).map_err(|_| "options must be a JSON object".to_string())?;
    let output = match map.get("output") {
        None | Some(Json::Null) => OutputType::F32,
        Some(Json::String(s)) => match s.as_str() {
            "f32" => OutputType::F32,
            "f64" => OutputType::F64,
            "native" => OutputType::Native,
            other => return Err(format!("unknown output '{}' (f32, f64, native)", other)),
        },
        Some(other) => return Err(format!("output must be a string, got {}", other)),
    };
    let mut options = ReadOptions::output(output);

    let indices = |value: &Json, what: &str, open_ended: bool| -> Result<Vec<usize>, String> {
        let items = value.as_array().ok_or_else(|| format!("{} must be an array", what))?;
        items
            .iter()
            .map(|v| match v {
                Json::Null if open_ended => Ok(usize::MAX),
                v => v
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| format!("{} must hold non-negative integers, got {}", what, v)),
            })
            .collect()
    };
    match map.get("region") {
        None | Some(Json::Null) => {}
        Some(Json::Object(region)) => {
            let start = indices(region.get("start").unwrap_or(&Json::Null), "region.start", false)?;
            let end = indices(region.get("end").unwrap_or(&Json::Null), "region.end", true)?;
            options = options.with_region(Region::new(start, end));
        }
        Some(other) => return Err(format!("region must be an object, got {}", other)),
    }
    match map.get("stride") {
        None | Some(Json::Null) => {}
        Some(value) => options = options.with_stride(indices(value, "stride", false)?),
    }
    let thumbnail = match map.get("thumbnail") {
        None | Some(Json::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| format!("thumbnail must be a positive integer, got {}", v))?,
        ),
    };
    match map.get("debayer") {
        None | Some(Json::Null) => {}
        Some(Json::String(s)) if s == "none" => {}
        Some(Json::String(s)) => options = options.with_debayer(s.parse::<Debayer>().map_err(|e| e.to_string())?),
        Some(other) => return Err(format!("debayer must be a string, got {}", other)),
    }
    match map.get("cfaPattern") {
        None | Some(Json::Null) => {}
        Some(Json::String(s)) => options = options.with_cfa_pattern(s.parse::<CfaPattern>().map_err(|e| e.to_string())?),
        Some(other) => return Err(format!("cfaPattern must be a string, got {}", other)),
    }
    match map.get("combineRgb") {
        None | Some(Json::Null) | Some(Json::Bool(false)) => {}
        Some(Json::Bool(true)) => options = options.with_combine_rgb(),
        Some(other) => return Err(format!("combineRgb must be a boolean, got {}", other)),
    }
    if thumbnail.is_some() && (options.region.is_some() || options.stride.is_some()) {
        return Err("thumbnail cannot be combined with region or stride".to_string());
    }
    if thumbnail.is_some() && options.debayer.is_some() {
        return Err("thumbnail cannot be combined with debayer".to_string());
    }
    Ok(ImageRequest { options, thumbnail })
}

// ---------------------------------------------------------------- images

/// Image metadata (shape, header, statistics) as a JSON buffer.
#[no_mangle]
pub extern "C" fn fixi_img_meta(img: i32) -> i32 {
    IMAGES.with(|t| match t.borrow().get(img) {
        Some(image) => json_buf(&image_json(image)),
        None => ERR_INVALID_HANDLE,
    })
}

/// Pointer to the image's pixels (type in the metadata's `dtype`, native
/// endianness, aligned for it); null for an invalid handle. Valid until
/// `fixi_img_free` or the next memory growth.
#[no_mangle]
pub extern "C" fn fixi_img_data_ptr(img: i32) -> *const u8 {
    IMAGES.with(|t| {
        t.borrow()
            .get(img)
            .map_or(std::ptr::null(), |i| data_ptr(&i.data))
    })
}

fn data_ptr(data: &PixelData) -> *const u8 {
    match data {
        PixelData::U8(v) => v.as_ptr(),
        PixelData::I8(v) => v.as_ptr() as *const u8,
        PixelData::I16(v) => v.as_ptr() as *const u8,
        PixelData::U16(v) => v.as_ptr() as *const u8,
        PixelData::I32(v) => v.as_ptr() as *const u8,
        PixelData::U32(v) => v.as_ptr() as *const u8,
        PixelData::I64(v) => v.as_ptr() as *const u8,
        PixelData::U64(v) => v.as_ptr() as *const u8,
        PixelData::F32(v) => v.as_ptr() as *const u8,
        PixelData::F64(v) => v.as_ptr() as *const u8,
    }
}

/// Pixel type code, cheaper than parsing the metadata: 1 uint8, 2 int8,
/// 3 int16, 4 uint16, 5 int32, 6 uint32, 7 int64, 8 uint64, 9 float32,
/// 10 float64; `ERR_INVALID_HANDLE` for an invalid handle.
#[no_mangle]
pub extern "C" fn fixi_img_dtype(img: i32) -> i32 {
    IMAGES.with(|t| {
        t.borrow().get(img).map_or(ERR_INVALID_HANDLE, |i| match i.data {
            PixelData::U8(_) => 1,
            PixelData::I8(_) => 2,
            PixelData::I16(_) => 3,
            PixelData::U16(_) => 4,
            PixelData::I32(_) => 5,
            PixelData::U32(_) => 6,
            PixelData::I64(_) => 7,
            PixelData::U64(_) => 8,
            PixelData::F32(_) => 9,
            PixelData::F64(_) => 10,
        })
    })
}

/// Size of the pixels in bytes; 0 for an invalid handle.
#[no_mangle]
pub extern "C" fn fixi_img_data_bytes(img: i32) -> usize {
    IMAGES.with(|t| {
        t.borrow()
            .get(img)
            .map_or(0, |i| i.data.len() * i.data.sample_size())
    })
}

/// Number of pixels; 0 for an invalid handle.
#[no_mangle]
pub extern "C" fn fixi_img_data_len(img: i32) -> usize {
    IMAGES.with(|t| t.borrow().get(img).map_or(0, |i| i.data.len()))
}

/// Frees an image.
#[no_mangle]
pub extern "C" fn fixi_img_free(img: i32) -> i32 {
    match IMAGES.with(|t| t.borrow_mut().remove(img)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

// -------------------------------------------------------------- analysis

/// Borrows `len` f32 values at `ptr`: an image's data (no copy) or a block
/// the caller allocated and filled.
fn pixels<'a, T>(ptr: *const T, len: usize, err_out: *mut u32) -> Result<&'a [T], i32> {
    if ptr.is_null() || len == 0 {
        return Err(fail(
            err_out,
            ERR_INVALID_ARGUMENT,
            "invalid_argument",
            "input buffer is empty".to_string(),
        ));
    }
    if (ptr as usize) % std::mem::align_of::<T>() != 0 {
        return Err(fail(
            err_out,
            ERR_INVALID_ARGUMENT,
            "invalid_argument",
            format!("pixel pointer is not {}-byte aligned", std::mem::align_of::<T>()),
        ));
    }
    // SAFETY: non-null, aligned, and the caller guarantees `len` readable
    // values that stay untouched for the duration of the call.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// zscale range of `len` f32 pixels at `data_ptr`, as a JSON buffer.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn fixi_zscale(
    data_ptr: *const f32,
    len: usize,
    width: usize,
    height: usize,
    contrast: f64,
    numsamples: usize,
    perline: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let data = match pixels(data_ptr, len, err_out) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let opts = ZscaleOptions {
        contrast,
        numsamples,
        perline,
    };
    zscale_buf(fixi::zscale(data, width, height, &opts), err_out)
}

/// [`fixi_zscale`] on `len` f64 pixels (an image read with output f64).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn fixi_zscale_f64(
    data_ptr: *const f64,
    len: usize,
    width: usize,
    height: usize,
    contrast: f64,
    numsamples: usize,
    perline: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let data = match pixels(data_ptr, len, err_out) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let opts = ZscaleOptions {
        contrast,
        numsamples,
        perline,
    };
    zscale_buf(fixi::zscale_f64(data, width, height, &opts), err_out)
}

fn zscale_buf(result: Result<fixi::ZscaleResult, Error>, err_out: *mut u32) -> i32 {
    match result {
        Ok(r) => json_buf(&json!({
            "z1": num(r.z1),
            "z2": num(r.z2),
            "samples": r.samples,
            "algorithm": "fixi-zscale-wasm-v1",
        })),
        Err(error) => fail_fixi(err_out, error),
    }
}

/// Star detection and HFR / FWHM on `len` f32 pixels at `data_ptr`, as a
/// JSON buffer. Zero sizes / radius select the defaults.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn fixi_star_metrics(
    data_ptr: *const f32,
    len: usize,
    width: usize,
    height: usize,
    sigma_threshold: f64,
    min_size: usize,
    max_size: usize,
    max_radius: f64,
    max_stars_returned: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let data = match pixels(data_ptr, len, err_out) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let opts = metrics_options(sigma_threshold, min_size, max_size, max_radius, max_stars_returned);
    metrics_buf(fixi::star_metrics(data, width, height, &opts), &opts, err_out)
}

/// [`fixi_star_metrics`] on `len` f64 pixels (an image read with output
/// f64): a large background keeps its precision.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn fixi_star_metrics_f64(
    data_ptr: *const f64,
    len: usize,
    width: usize,
    height: usize,
    sigma_threshold: f64,
    min_size: usize,
    max_size: usize,
    max_radius: f64,
    max_stars_returned: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let data = match pixels(data_ptr, len, err_out) {
        Ok(data) => data,
        Err(code) => return code,
    };
    let opts = metrics_options(sigma_threshold, min_size, max_size, max_radius, max_stars_returned);
    metrics_buf(fixi::star_metrics_f64(data, width, height, &opts), &opts, err_out)
}

/// Zero sizes / radius select the defaults.
fn metrics_options(
    sigma_threshold: f64,
    min_size: usize,
    max_size: usize,
    max_radius: f64,
    max_stars_returned: usize,
) -> StarMetricsOptions {
    StarMetricsOptions {
        sigma_threshold,
        min_size: min_size.max(1),
        max_size: if max_size == 0 { 1024 } else { max_size },
        max_radius: if max_radius > 0.0 { max_radius } else { 12.0 },
        max_stars_returned: if max_stars_returned == 0 { 500 } else { max_stars_returned },
    }
}

fn metrics_buf(result: Result<StarMetrics, Error>, opts: &StarMetricsOptions, err_out: *mut u32) -> i32 {
    match result {
        Ok(metrics) => json_buf(&metrics_json(&metrics, opts.max_stars_returned)),
        Err(error) => fail_fixi(err_out, error),
    }
}

// --------------------------------------------------------------- buffers

/// Pointer to a buffer's bytes; null for an invalid or empty buffer.
#[no_mangle]
pub extern "C" fn fixi_buf_ptr(buf: i32) -> *const u8 {
    BUFS.with(|t| {
        t.borrow()
            .get(buf)
            .filter(|b| !b.is_empty())
            .map_or(std::ptr::null(), |b| b.as_ptr())
    })
}

/// Length of a buffer; 0 for an invalid handle.
#[no_mangle]
pub extern "C" fn fixi_buf_len(buf: i32) -> usize {
    BUFS.with(|t| t.borrow().get(buf).map_or(0, |b| b.len()))
}

/// Frees a buffer.
#[no_mangle]
pub extern "C" fn fixi_buf_free(buf: i32) -> i32 {
    match BUFS.with(|t| t.borrow_mut().remove(buf)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

// ------------------------------------------------------------------ JSON
//
// Shapes are those of fixi 0.8 (hand-written JSON) plus additive fields;
// test/snapshot.test.js holds them to it.

/// JSON has no NaN or Infinity: those become null.
fn num(value: f64) -> Json {
    if value.is_finite() {
        json!(value)
    } else {
        Json::Null
    }
}

fn value_json(value: &Value) -> Json {
    match value {
        Value::Bool(v) => json!(v),
        Value::Int(v) => json!(v),
        Value::Float(v) => num(*v),
        Value::String(v) => json!(v),
        // The flat `header` object keeps its pre-spec-4 shape: a big
        // integer was a number there.
        Value::BigInt(_) => value.as_f64().map_or(Json::Null, num),
        Value::Complex(re, im) => json!([num(*re), num(*im)]),
        Value::Undefined => Json::Null,
    }
}

/// One card of `fixi_doc_header`: `{keyword, kind, value, valueType,
/// comment}`; a big integer is its exact decimal text.
fn card_json(card: &Card) -> Json {
    let kind = match card.kind {
        CardKind::Value => "value",
        CardKind::Commentary => "commentary",
        CardKind::Hierarch => "hierarch",
        CardKind::End => "end",
    };
    let value = match &card.value {
        Some(Value::BigInt(v)) => json!(v),
        Some(v) => value_json(v),
        None => Json::Null,
    };
    json!({
        "keyword": card.keyword,
        "kind": kind,
        "value": value,
        "valueType": card.value.as_ref().map(Value::type_name),
        "comment": card.comment,
    })
}

/// The header of HDU `index` in file order, as a JSON buffer:
/// `{hdu, cards: [{keyword, kind, value, valueType, comment}]}` (`END` left
/// out). For a tile-compressed image, the image header.
#[no_mangle]
pub extern "C" fn fixi_doc_header(doc: i32, index: usize, err_out: *mut u32) -> i32 {
    clear(err_out);
    DOCS.with(|t| {
        let docs = t.borrow();
        let Some(doc) = docs.get(doc) else {
            return fail(
                err_out,
                ERR_INVALID_HANDLE,
                "invalid_handle",
                format!("unknown document handle {}", doc),
            );
        };
        match doc.header(index) {
            Ok(header) => json_buf(&json!({
                "hdu": index,
                "cards": header
                    .iter()
                    .filter(|c| c.kind != CardKind::End)
                    .map(card_json)
                    .collect::<Vec<_>>(),
            })),
            Err(error) => fail_fixi(err_out, error),
        }
    })
}

fn map_json<'a>(values: impl Iterator<Item = (&'a str, &'a Value)>) -> Json {
    Json::Object(
        values
            .map(|(k, v)| (k.to_string(), value_json(v)))
            .collect(),
    )
}

fn header_json(header: &Header) -> Json {
    map_json(header.values().iter().map(|(k, v)| (k.as_str(), v)))
}

fn warnings_json(warnings: &[Warning]) -> Json {
    Json::Array(
        warnings
            .iter()
            .map(|w| json!({ "code": w.code, "hdu": w.hdu, "message": w.message }))
            .collect(),
    )
}

fn compression_json(c: &fixi::Compression) -> Json {
    json!({ "type": c.codec, "tile": c.tile, "quantize": c.quantize })
}

fn hdu_json(hdu: &Hdu) -> Json {
    let mut out = json!({
        "index": hdu.index,
        "kind": hdu.kind_name(),
        "bitpix": hdu.bitpix,
        "naxis": hdu.naxis,
        "axes": hdu.shape,
        "extname": hdu.extname,
        "dataOffset": hdu.data_offset,
        "dataLength": hdu.data_len,
        "cardCount": hdu.header.raw_cards().len(),
    });
    if let Some(c) = &hdu.compression {
        out["compression"] = compression_json(c);
    }
    out
}

fn summary_json(doc: &Document) -> Json {
    let mut out = Map::new();
    out.insert("api_version".into(), json!(API_VERSION));
    if doc.format() == Format::Xisf {
        out.insert("format".into(), json!("xisf"));
    }
    out.insert(
        "hdus".into(),
        Json::Array(doc.hdus().iter().map(hdu_json).collect()),
    );
    out.insert("warnings".into(), warnings_json(doc.warnings()));
    Json::Object(out)
}

fn image_json(image: &Image) -> Json {
    let mut out = Map::new();
    out.insert("index".into(), json!(image.index));
    out.insert("extname".into(), json!(image.extname));
    // -32 for f32 output (as always), -64 for f64, the stored BITPIX for
    // native.
    let bitpix = image.header.get("BITPIX").and_then(Value::as_i64).unwrap_or(-32);
    out.insert("bitpix".into(), json!(bitpix));
    out.insert("dtype".into(), json!(image.data.dtype()));
    out.insert("naxis".into(), json!(image.naxis));
    out.insert("axes".into(), json!(image.shape));
    out.insert("dmin".into(), num(image.min));
    out.insert("dmax".into(), num(image.max));
    out.insert("blankCount".into(), json!(image.blank_count));
    out.insert("nanCount".into(), json!(image.nan_count));
    out.insert("warnings".into(), warnings_json(&image.warnings));
    if image.output == OutputType::Native {
        let scaling = image.scaling.map_or(
            Json::Null,
            |s| json!({ "bzero": num(s.bzero), "bscale": num(s.bscale), "blank": s.blank }),
        );
        out.insert("scaling".into(), scaling);
    }
    out.insert("header".into(), header_json(&image.header));
    out.insert("cards".into(), json!(image.header.raw_cards()));
    if let Some(c) = &image.compression {
        out.insert("compression".into(), compression_json(c));
    }
    if let Some(h) = &image.compressed_header {
        out.insert("compressedHeader".into(), header_json(h));
    }
    if let Some(cfa) = &image.cfa {
        out.insert(
            "cfa".into(),
            json!({
                "pattern": cfa.pattern.as_str(),
                "effective": cfa.effective().as_str(),
                "xOffset": cfa.x_offset,
                "yOffset": cfa.y_offset,
                "rowOrder": cfa.row_order,
                "source": cfa.source.as_str(),
            }),
        );
    }
    if image.is_rgb() {
        out.insert("color".into(), json!("rgb"));
    }
    if image.format == Format::Xisf {
        let properties: &BTreeMap<String, Value> = &image.properties;
        out.insert(
            "properties".into(),
            map_json(properties.iter().map(|(k, v)| (k.as_str(), v))),
        );
        out.insert("format".into(), json!("xisf"));
    }
    Json::Object(out)
}

fn metrics_json(metrics: &StarMetrics, max_returned: usize) -> Json {
    let summary = metrics.summary();
    let limit = metrics.stars.len().min(max_returned);
    json!({
        "count": metrics.stars.len(),
        "background": num(metrics.background),
        "noise": num(metrics.noise),
        "threshold": num(metrics.threshold),
        "hfr": { "median": num(summary.hfr.median), "mean": num(summary.hfr.mean), "stddev": num(summary.hfr.stddev) },
        "fwhm": { "median": num(summary.fwhm.median), "mean": num(summary.fwhm.mean), "stddev": num(summary.fwhm.stddev) },
        "eccentricity": { "median": num(summary.eccentricity.median), "mean": num(summary.eccentricity.mean) },
        "rejectedNaN": metrics.rejected_nan,
        "warnings": warnings_json(&metrics.warnings),
        "returned": limit,
        "stars": metrics.stars.iter().take(limit).map(|s| json!({
            "x": num(s.x),
            "y": num(s.y),
            "peak": num(s.peak),
            "flux": num(s.flux),
            "hfr": num(s.hfr),
            "fwhm": num(s.fwhm),
            "sigmaX": num(s.sigma_x),
            "sigmaY": num(s.sigma_y),
            "eccentricity": num(s.eccentricity),
        })).collect::<Vec<_>>(),
        "algorithm": "fixi-photometry-v2",
    })
}

#[cfg(test)]
mod tests;
