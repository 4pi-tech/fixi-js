//! Writing FITS (spec 8): a writer handle that HDUs are added to one by one.
//!
//! `fixi_writer_new()` → handle; `fixi_writer_add(w, opts, data)` per HDU;
//! `fixi_writer_finish(w)` → blob (`{warnings}` + the file); then
//! `fixi_writer_free(w)`.

use std::cell::RefCell;

use fixi::{is_standard_keyword, Card, FitsWriter, Header, PixelData, Value, WriteImageOptions};
use serde_json::{json, Map, Value as Json};

use super::{
    clear, fail, fail_fixi, new_blob, warnings_json, Table, ERR_INVALID_ARGUMENT, ERR_INVALID_HANDLE,
};

thread_local! {
    static WRITERS: RefCell<Table<FitsWriter>> = const { RefCell::new(Table::new()) };
}

/// A new, empty FITS file.
#[no_mangle]
pub extern "C" fn fixi_writer_new() -> i32 {
    WRITERS.with(|t| t.borrow_mut().insert(FitsWriter::new()))
}

/// Frees a writer (also after `fixi_writer_finish`, which leaves it empty).
#[no_mangle]
pub extern "C" fn fixi_writer_free(writer: i32) -> i32 {
    match WRITERS.with(|t| t.borrow_mut().remove(writer)) {
        Some(_) => 0,
        None => ERR_INVALID_HANDLE,
    }
}

/// Adds an HDU. `opts` (JSON): `{header: [cards], values: {...}, dtype,
/// shape, bitpix, scaling: {bzero, bscale}, blank, checksum}`; `dtype`
/// absent (and no data) for an empty primary HDU. Cards are `{keyword,
/// kind?, value, valueType?, comment?}` (the `fixi_doc_header` shape) or
/// 80-character card lines; `values` (a flat keyword map, as the `header` of
/// an image read) then overrides the values that differ. `data`: the pixels as
/// little-endian bytes of `dtype` (`uint8` ... `float64`). Returns 0.
#[no_mangle]
pub extern "C" fn fixi_writer_add(
    writer: i32,
    opts_ptr: *const u8,
    opts_len: usize,
    data_ptr: *const u8,
    data_len: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let invalid = |err_out, message: String| fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message);
    let opts = match bytes(opts_ptr, opts_len).and_then(|raw| {
        serde_json::from_slice::<Map<String, Json>>(raw).map_err(|_| "options must be a JSON object".to_string())
    }) {
        Ok(o) => o,
        Err(m) => return invalid(err_out, m),
    };
    let header = match header(opts.get("header")).and_then(|h| overlay(h, opts.get("values"))) {
        Ok(h) => h,
        Err(m) => return invalid(err_out, m),
    };
    let data = match opts.get("dtype").and_then(Json::as_str) {
        None => None,
        Some(dtype) => match bytes(data_ptr, data_len).and_then(|raw| pixels(dtype, raw)) {
            Ok(d) => Some(d),
            Err(m) => return invalid(err_out, m),
        },
    };
    let options = match write_options(&opts) {
        Ok(o) => o,
        Err(m) => return invalid(err_out, m),
    };
    WRITERS.with(|t| {
        let mut writers = t.borrow_mut();
        let Some(w) = writers.get_mut(writer) else {
            return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown writer handle {}", writer));
        };
        let result = match &data {
            Some(d) => w.add_image(&header, d, &options),
            None => w.add_empty_primary(&header),
        };
        match result {
            Ok(()) => 0,
            Err(e) => fail_fixi(err_out, e),
        }
    })
}

/// The file, as a blob: metadata `{warnings}`, payload the FITS bytes. The
/// writer is left empty (free it with `fixi_writer_free`).
#[no_mangle]
pub extern "C" fn fixi_writer_finish(writer: i32, err_out: *mut u32) -> i32 {
    clear(err_out);
    let taken = WRITERS.with(|t| t.borrow_mut().get_mut(writer).map(std::mem::take));
    let Some(w) = taken else {
        return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown writer handle {}", writer));
    };
    let warnings = warnings_json(w.warnings());
    match w.finish() {
        Ok(bytes) => new_blob(&json!({ "warnings": warnings }), bytes),
        Err(e) => fail_fixi(err_out, e),
    }
}

fn bytes<'a>(ptr: *const u8, len: usize) -> Result<&'a [u8], String> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err("null pointer".into());
    }
    // SAFETY: the caller wrote `len` bytes at `ptr` in this module's memory.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

fn pixels(dtype: &str, raw: &[u8]) -> Result<PixelData, String> {
    fn le<T, const N: usize>(raw: &[u8], f: fn([u8; N]) -> T) -> Result<Vec<T>, String> {
        let (chunks, rest) = raw.as_chunks::<N>();
        if !rest.is_empty() {
            return Err(format!("{} bytes is not a whole number of {}-byte samples", raw.len(), N));
        }
        Ok(chunks.iter().map(|c| f(*c)).collect())
    }
    Ok(match dtype {
        "uint8" => PixelData::U8(raw.to_vec()),
        "int8" => PixelData::I8(raw.iter().map(|&b| b as i8).collect()),
        "int16" => PixelData::I16(le(raw, i16::from_le_bytes)?),
        "uint16" => PixelData::U16(le(raw, u16::from_le_bytes)?),
        "int32" => PixelData::I32(le(raw, i32::from_le_bytes)?),
        "uint32" => PixelData::U32(le(raw, u32::from_le_bytes)?),
        "int64" => PixelData::I64(le(raw, i64::from_le_bytes)?),
        "uint64" => PixelData::U64(le(raw, u64::from_le_bytes)?),
        "float32" => PixelData::F32(le(raw, f32::from_le_bytes)?),
        "float64" => PixelData::F64(le(raw, f64::from_le_bytes)?),
        other => return Err(format!("unknown dtype '{}'", other)),
    })
}

fn write_options(opts: &Map<String, Json>) -> Result<WriteImageOptions, String> {
    let mut out = WriteImageOptions::default();
    if let Some(b) = opts.get("bitpix").filter(|v| !v.is_null()) {
        out.bitpix = Some(b.as_i64().ok_or("bitpix must be an integer")? as i32);
    }
    if let Some(s) = opts.get("scaling").filter(|v| !v.is_null()) {
        let get = |k: &str, default: f64| -> Result<f64, String> {
            match s.get(k) {
                None | Some(Json::Null) => Ok(default),
                Some(v) => v.as_f64().ok_or_else(|| format!("scaling.{} must be a number", k)),
            }
        };
        out.scaling = Some((get("bzero", 0.0)?, get("bscale", 1.0)?));
    }
    if let Some(b) = opts.get("blank").filter(|v| !v.is_null()) {
        out.blank = Some(match b {
            Json::String(s) => s.parse::<i64>().map_err(|_| "blank must be an integer")?,
            _ => b.as_i64().ok_or("blank must be an integer")?,
        });
    }
    if let Some(c) = opts.get("checksum").filter(|v| !v.is_null()) {
        out.checksum = c.as_bool().ok_or("checksum must be a boolean")?;
    }
    if let Some(shape) = opts.get("shape").filter(|v| !v.is_null()) {
        let axes = shape.as_array().ok_or("shape must be an array")?;
        out.shape = Some(
            axes.iter()
                .map(|a| a.as_u64().map(|n| n as usize).ok_or("shape entries must be integers"))
                .collect::<Result<_, _>>()?,
        );
    }
    Ok(out)
}

/// Keywords as given; one that is a standard keyword once upper-cased is
/// upper-cased (`object` → `OBJECT`), anything else becomes `HIERARCH`.
fn keyword(raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    if is_standard_keyword(&upper) {
        upper
    } else {
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn header(cards: Option<&Json>) -> Result<Header, String> {
    let Some(cards) = cards.filter(|c| !c.is_null()) else {
        return Ok(Header::default());
    };
    let cards = cards.as_array().ok_or("header must be an array of cards")?;
    if !cards.is_empty() && cards.iter().all(Json::is_string) {
        let lines: Vec<&str> = cards.iter().filter_map(Json::as_str).collect();
        return Ok(Header::parse(&lines).0);
    }
    let mut out = Vec::with_capacity(cards.len());
    for (i, c) in cards.iter().enumerate() {
        let c = c.as_object().ok_or_else(|| format!("header card {} must be an object", i))?;
        let key = c.get("keyword").and_then(Json::as_str).unwrap_or("");
        let comment = c.get("comment").and_then(Json::as_str);
        let value = c.get("value").unwrap_or(&Json::Null);
        if c.get("kind").and_then(Json::as_str) == Some("commentary") {
            let text = comment.or_else(|| value.as_str()).unwrap_or("");
            out.push(Card::commentary(&keyword(key), text));
            continue;
        }
        if key.trim().is_empty() {
            return Err(format!("header card {} has no keyword", i));
        }
        let value = card_value(value, c.get("valueType").and_then(Json::as_str))
            .map_err(|m| format!("header card {} ({}): {}", i, key, m))?;
        out.push(Card::new(&keyword(key), value, comment));
    }
    Ok(Header::from_cards(out, Vec::new()))
}

/// Flat keyword values that differ from the header's replace them (new
/// keywords are added). `HISTORY__n` / `COMMENT__n` are left to the cards.
fn overlay(mut header: Header, values: Option<&Json>) -> Result<Header, String> {
    let Some(values) = values.filter(|v| !v.is_null()) else {
        return Ok(header);
    };
    let values = values.as_object().ok_or("values must be an object")?;
    for (k, v) in values {
        if k.starts_with("HISTORY__") || k.starts_with("COMMENT__") || v.is_null() {
            continue;
        }
        let value = card_value(v, None).map_err(|m| format!("values.{}: {}", k, m))?;
        let same = match (header.get(k), &value) {
            (Some(old), new) if old == new => true,
            // The flat map gives big integers as numbers.
            (Some(old @ Value::BigInt(_)), Value::Float(f)) => old.as_f64() == Some(*f),
            (Some(Value::Float(a)), Value::Int(b)) => *a == *b as f64,
            _ => false,
        };
        if !same {
            header.insert(keyword(k), value);
        }
    }
    Ok(header)
}

fn card_value(v: &Json, value_type: Option<&str>) -> Result<Value, String> {
    let number = |v: &Json| v.as_f64().ok_or_else(|| "expected a number".to_string());
    Ok(match (value_type, v) {
        (_, Json::Null) | (Some("undefined"), _) => Value::Undefined,
        (Some("biginteger"), Json::String(s)) | (Some("integer"), Json::String(s)) => {
            match s.trim().parse::<i64>() {
                Ok(i) => Value::Int(i),
                Err(_) if s.trim().trim_start_matches(['+', '-']).bytes().all(|b| b.is_ascii_digit()) => {
                    Value::BigInt(s.trim().trim_start_matches('+').to_string())
                }
                Err(_) => return Err(format!("'{}' is not an integer", s)),
            }
        }
        (Some("real"), v) => Value::Float(number(v)?),
        (Some("complex"), Json::Array(a)) | (None, Json::Array(a)) if a.len() == 2 => {
            Value::Complex(number(&a[0])?, number(&a[1])?)
        }
        (_, Json::Bool(b)) => Value::Bool(*b),
        (_, Json::Number(n)) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => Value::Int(i),
            (None, Some(u)) => Value::BigInt(u.to_string()),
            _ => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        (_, Json::String(s)) => Value::String(s.clone()),
        (_, other) => return Err(format!("unsupported value {}", other)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_from_json() {
        let h = header(Some(&json!([
            { "keyword": "object", "value": "M57", "comment": "target" },
            { "keyword": "EXPTIME", "value": 30 },
            { "keyword": "GAIN", "value": 2, "valueType": "real" },
            { "keyword": "BZERO", "value": "9223372036854775808", "valueType": "biginteger" },
            { "keyword": "CPLX", "value": [1.5, -2] },
            { "keyword": "UNDEF", "value": null },
            { "keyword": "eso det chip name", "value": "CCD-44" },
            { "keyword": "HISTORY", "kind": "commentary", "comment": "step 1" },
        ])))
        .unwrap();
        assert_eq!(h.get_str("OBJECT"), Some("M57"));
        assert_eq!(h.get("EXPTIME"), Some(&Value::Int(30)));
        assert_eq!(h.get("GAIN"), Some(&Value::Float(2.0)));
        assert_eq!(h.get("BZERO"), Some(&Value::BigInt("9223372036854775808".into())));
        assert_eq!(h.get("CPLX"), Some(&Value::Complex(1.5, -2.0)));
        assert_eq!(h.get_all("UNDEF").next().unwrap().value, Some(Value::Undefined));
        assert_eq!(h.get_str("eso det chip name"), Some("CCD-44"));
        assert_eq!(h.history().collect::<Vec<_>>(), ["step 1"]);
        assert!(header(Some(&json!([{ "value": 1 }]))).is_err());

        // Raw lines, then the flat values of a read image on top.
        let h = header(Some(&json!([
            "SIMPLE  =                    T",
            "BITPIX  =                   16 / bits",
            "CRPIX1  =                 10.5",
            "BZERO   =  9223372036854775808",
            "END",
        ])))
        .unwrap();
        let h = overlay(h, Some(&json!({ "BITPIX": -32, "CRPIX1": 5.5, "BZERO": 9223372036854775808.0, "NEW": 1 }))).unwrap();
        assert_eq!(h.get("BITPIX"), Some(&Value::Int(-32)));
        assert_eq!(h.cards()[1].comment.as_deref(), Some("bits"));
        assert_eq!(h.get("CRPIX1"), Some(&Value::Float(5.5)));
        assert_eq!(h.get("BZERO"), Some(&Value::BigInt("9223372036854775808".into())));
        assert_eq!(h.get("NEW"), Some(&Value::Int(1)));
    }

    #[test]
    fn pixels_from_le_bytes() {
        assert_eq!(pixels("uint16", &[1, 0, 0xff, 0xff]).unwrap(), PixelData::U16(vec![1, 65535]));
        assert!(pixels("int32", &[1, 2, 3]).is_err());
        assert!(pixels("complex", &[]).is_err());
    }
}
