use std::collections::BTreeMap;
use std::slice;
use std::sync::{Mutex, MutexGuard};

mod compression;
mod fits;
mod photometry;
mod xisf;
mod zscale;

pub(crate) const FITS_BLOCK_SIZE: usize = 2880;
pub(crate) const FITS_CARD_SIZE: usize = 80;
pub(crate) const VALID_BITPIX: [i32; 6] = [8, 16, 32, 64, -32, -64];
pub(crate) const API_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub(crate) enum HeaderValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedHdu {
    pub(crate) index: usize,
    pub(crate) header: BTreeMap<String, HeaderValue>,
    pub(crate) cards: Vec<String>,
    pub(crate) data_offset: usize,
    pub(crate) data_length: usize,
    pub(crate) extname: Option<String>,
    pub(crate) bitpix: Option<i32>,
    pub(crate) naxis: Option<i32>,
    pub(crate) axes: Vec<usize>,
    pub(crate) is_image: bool,
}

/// A non-fatal anomaly met while decoding. Carried by the result, never
/// logged and never silently dropped.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Warning {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl Warning {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// JSON number for an f64; JSON has no NaN or Infinity, so those become null.
pub(crate) fn json_f64(value: f64) -> String {
    if value.is_finite() {
        value.to_string()
    } else {
        "null".to_string()
    }
}

pub(crate) fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn warnings_to_json(warnings: &[Warning]) -> String {
    let mut out = String::from("[");
    for (i, warning) in warnings.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"code\":\"{}\",\"message\":\"{}\"}}",
            json_escape(warning.code),
            json_escape(&warning.message)
        ));
    }
    out.push(']');
    out
}

#[derive(Debug)]
pub(crate) struct DecodedImage {
    pub(crate) meta_json: String,
    pub(crate) image: Vec<f32>,
}

static LAST_JSON: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static LAST_IMAGE: Mutex<Vec<f32>> = Mutex::new(Vec::new());
static LAST_ERROR: Mutex<Vec<u8>> = Mutex::new(Vec::new());

#[no_mangle]
pub extern "C" fn fixi_version_ptr() -> *const u8 {
    API_VERSION.as_ptr()
}

#[no_mangle]
pub extern "C" fn fixi_version_len() -> usize {
    API_VERSION.len()
}

#[no_mangle]
pub extern "C" fn fixi_alloc(len: usize) -> *mut u8 {
    let mut buffer = Vec::<u8>::with_capacity(len);
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

#[no_mangle]
pub extern "C" fn fixi_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    unsafe {
        let _ = Vec::from_raw_parts(ptr, len, len);
    }
}

#[no_mangle]
pub extern "C" fn fixi_parse_summary(input_ptr: *const u8, input_len: usize, strict: u32) -> i32 {
    let bytes = match get_input_slice(input_ptr, input_len) {
        Ok(bytes) => bytes,
        Err(error) => return set_error(error),
    };

    if xisf::is_xisf(bytes) {
        return match xisf::parse_xisf(bytes, strict != 0) {
            Ok(parsed) => {
                set_last_json(xisf::summary_to_json(&parsed).into_bytes());
                set_last_image(Vec::new());
                clear_error();
                0
            }
            Err(error) => set_error(error),
        };
    }

    match fits::parse_hdus(bytes, strict != 0) {
        Ok(hdus) => {
            set_last_json(fits::summary_to_json(&hdus).into_bytes());
            set_last_image(Vec::new());
            clear_error();
            0
        }
        Err(error) => set_error(error),
    }
}

#[no_mangle]
pub extern "C" fn fixi_extract_image(
    input_ptr: *const u8,
    input_len: usize,
    hdu_index: usize,
    strict: u32,
) -> i32 {
    let bytes = match get_input_slice(input_ptr, input_len) {
        Ok(bytes) => bytes,
        Err(error) => return set_error(error),
    };

    if xisf::is_xisf(bytes) {
        let parsed = match xisf::parse_xisf(bytes, strict != 0) {
            Ok(parsed) => parsed,
            Err(error) => return set_error(error),
        };
        return match xisf::decode_image(bytes, &parsed, hdu_index) {
            Ok(decoded) => {
                set_last_json(decoded.meta_json.into_bytes());
                set_last_image(decoded.image);
                clear_error();
                0
            }
            Err(error) => set_error(error),
        };
    }

    let hdus = match fits::parse_hdus(bytes, strict != 0) {
        Ok(hdus) => hdus,
        Err(error) => return set_error(error),
    };

    let hdu = match hdus.get(hdu_index) {
        Some(hdu) => hdu,
        None => return set_error(format!("HDU index out of range: {}", hdu_index)),
    };

    if !hdu.is_image {
        return set_error(format!("HDU {} is not an image extension", hdu.index));
    }

    match fits::decode_image_hdu(bytes, hdu, strict != 0) {
        Ok(decoded) => {
            set_last_json(decoded.meta_json.into_bytes());
            set_last_image(decoded.image);
            clear_error();
            0
        }
        Err(error) => set_error(error),
    }
}

#[no_mangle]
pub extern "C" fn fixi_compute_zscale(
    input_ptr: *const u8,
    input_len: usize,
    width: usize,
    height: usize,
    contrast: f64,
    numsamples: usize,
    perline: usize,
) -> i32 {
    let bytes = match get_input_slice(input_ptr, input_len) {
        Ok(bytes) => bytes,
        Err(error) => return set_error(error),
    };

    let values = match zscale::parse_f32_le_values(bytes) {
        Ok(values) => values,
        Err(error) => return set_error(error),
    };

    match zscale::compute_zscale_range(&values, width, height, contrast, numsamples, perline) {
        Ok((z1, z2, samples)) => {
            set_last_json(
                format!(
                    "{{\"z1\":{},\"z2\":{},\"samples\":{},\"algorithm\":\"fixi-zscale-wasm-v1\"}}",
                    z1, z2, samples
                )
                .into_bytes(),
            );
            set_last_image(Vec::new());
            clear_error();
            0
        }
        Err(error) => set_error(error),
    }
}

#[no_mangle]
pub extern "C" fn fixi_compute_star_metrics(
    input_ptr: *const u8,
    input_len: usize,
    width: usize,
    height: usize,
    sigma_threshold: f64,
    min_size: usize,
    max_size: usize,
    max_radius: f64,
    max_stars_returned: usize,
) -> i32 {
    let bytes = match get_input_slice(input_ptr, input_len) {
        Ok(bytes) => bytes,
        Err(error) => return set_error(error),
    };

    let pixels = match zscale::parse_f32_le_values(bytes) {
        Ok(values) => values,
        Err(error) => return set_error(error),
    };

    let opts = photometry::StarMetricsOptions {
        sigma_threshold,
        min_size: min_size.max(1),
        max_size: if max_size == 0 { 1024 } else { max_size },
        max_radius: if max_radius <= 0.0 { 12.0 } else { max_radius },
        max_stars_returned: if max_stars_returned == 0 { 500 } else { max_stars_returned },
    };

    let pixels_f32: Vec<f32> = pixels.into_iter().map(|v| v as f32).collect();
    match photometry::compute_star_metrics(&pixels_f32, width, height, opts) {
        Ok(metrics) => {
            let json = photometry::metrics_to_json(&metrics, opts.max_stars_returned);
            set_last_json(json.into_bytes());
            set_last_image(Vec::new());
            clear_error();
            0
        }
        Err(error) => set_error(error),
    }
}

#[no_mangle]
pub extern "C" fn fixi_last_json_ptr() -> *const u8 {
    let guard = lock_or_recover(&LAST_JSON);
    if guard.is_empty() {
        std::ptr::null()
    } else {
        guard.as_ptr()
    }
}

#[no_mangle]
pub extern "C" fn fixi_last_json_len() -> usize {
    let guard = lock_or_recover(&LAST_JSON);
    guard.len()
}

#[no_mangle]
pub extern "C" fn fixi_last_image_ptr() -> *const f32 {
    let guard = lock_or_recover(&LAST_IMAGE);
    if guard.is_empty() {
        std::ptr::null()
    } else {
        guard.as_ptr()
    }
}

#[no_mangle]
pub extern "C" fn fixi_last_image_len() -> usize {
    let guard = lock_or_recover(&LAST_IMAGE);
    guard.len()
}

#[no_mangle]
pub extern "C" fn fixi_last_error_ptr() -> *const u8 {
    let guard = lock_or_recover(&LAST_ERROR);
    if guard.is_empty() {
        std::ptr::null()
    } else {
        guard.as_ptr()
    }
}

#[no_mangle]
pub extern "C" fn fixi_last_error_len() -> usize {
    let guard = lock_or_recover(&LAST_ERROR);
    guard.len()
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn get_input_slice<'a>(input_ptr: *const u8, input_len: usize) -> Result<&'a [u8], String> {
    if input_len == 0 {
        return Err("input buffer is empty".to_string());
    }

    if input_ptr.is_null() {
        return Err("input pointer is null".to_string());
    }

    Ok(unsafe { slice::from_raw_parts(input_ptr, input_len) })
}

fn set_last_json(json: Vec<u8>) {
    let mut guard = lock_or_recover(&LAST_JSON);
    *guard = json;
}

fn set_last_image(image: Vec<f32>) {
    let mut guard = lock_or_recover(&LAST_IMAGE);
    *guard = image;
}

fn clear_error() {
    let mut guard = lock_or_recover(&LAST_ERROR);
    guard.clear();
}

fn set_error(message: String) -> i32 {
    {
        let mut guard = lock_or_recover(&LAST_ERROR);
        *guard = message.into_bytes();
    }
    {
        let mut guard = lock_or_recover(&LAST_JSON);
        guard.clear();
    }
    {
        let mut guard = lock_or_recover(&LAST_IMAGE);
        guard.clear();
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(line: &str) -> [u8; FITS_CARD_SIZE] {
        let mut out = [b' '; FITS_CARD_SIZE];
        let bytes = line.as_bytes();
        let len = bytes.len().min(FITS_CARD_SIZE);
        out[..len].copy_from_slice(&bytes[..len]);
        out
    }

    fn make_simple_fits_i16() -> Vec<u8> {
        let mut header = Vec::new();
        header.extend_from_slice(&card("SIMPLE  =                    T"));
        header.extend_from_slice(&card("BITPIX  =                   16"));
        header.extend_from_slice(&card("NAXIS   =                    2"));
        header.extend_from_slice(&card("NAXIS1  =                    2"));
        header.extend_from_slice(&card("NAXIS2  =                    2"));
        header.extend_from_slice(&card("END"));
        header.resize(FITS_BLOCK_SIZE, b' ');

        let pixels = [1i16, 2i16, 3i16, 4i16];
        let mut data = Vec::new();
        for value in pixels {
            data.extend_from_slice(&value.to_be_bytes());
        }
        data.resize(FITS_BLOCK_SIZE, 0);

        let mut fits = Vec::new();
        fits.extend_from_slice(&header);
        fits.extend_from_slice(&data);
        fits
    }

    #[test]
    fn parse_summary_works() {
        let fits = make_simple_fits_i16();
        let hdus = fits::parse_hdus(&fits, true).expect("summary parse should succeed");
        assert_eq!(hdus.len(), 1);
        assert_eq!(hdus[0].bitpix, Some(16));
        assert_eq!(hdus[0].naxis, Some(2));
        assert_eq!(hdus[0].axes, vec![2, 2]);
        assert!(hdus[0].is_image);

        let summary = fits::summary_to_json(&hdus);
        assert!(summary.contains("\"kind\":\"image\""));
    }

    #[test]
    fn decode_image_works() {
        let fits = make_simple_fits_i16();
        let hdus = fits::parse_hdus(&fits, true).expect("summary parse should succeed");
        let decoded = fits::decode_image_hdu(&fits, &hdus[0], true).expect("image decode should succeed");
        assert!(decoded.meta_json.contains("\"bitpix\":-32"));
        assert_eq!(decoded.image.len(), 4);
        assert!((decoded.image[0] - 1.0).abs() < f32::EPSILON);
        assert!((decoded.image[3] - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn zscale_range_works() {
        let mut values = Vec::new();
        for i in 0..10_000usize {
            values.push((i as f64) * 0.01);
        }
        let (z1, z2, samples) =
            zscale::compute_zscale_range(&values, 100, 100, 0.25, 600, 120)
                .expect("zscale should succeed");
        assert!(samples > 0);
        assert!(z1.is_finite());
        assert!(z2.is_finite());
        assert!(z2 >= z1);
    }
}
