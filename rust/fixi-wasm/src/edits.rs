//! Header editing exports (spec 11, phase 1).
//!
//! `fixi_doc_editable_cards(doc, index)` -> JSON buffer `{hdu, cards}`, each
//! card `{position, keyword, kind, value, valueType, comment, raw}`.
//! `fixi_doc_edit_header(doc, index, json)` -> blob: meta `{parts, length,
//! cards, warnings}`, data the new header. In `parts`, `{start, end}` is a
//! byte range of the original file and `{header: true}` the blob's data.

use serde_json::{json, Map, Value as Json};

use fixi::{CardEdit, CardKind, ChecksumPolicy, HeaderEditOptions, Part, Value};

use super::{card_json, clear, fail, fail_fixi, json_buf, new_blob, warnings_json, DOCS, ERR_INVALID_ARGUMENT, ERR_INVALID_HANDLE};

fn input(ptr: *const u8, len: usize) -> Result<Map<String, Json>, String> {
    if len == 0 || ptr.is_null() {
        return Err("the edit must be a JSON object".to_string());
    }
    // SAFETY: the caller wrote `len` bytes at `ptr`.
    let raw = unsafe { std::slice::from_raw_parts(ptr, len) };
    serde_json::from_slice(raw).map_err(|_| "the edit must be a JSON object".to_string())
}

/// A card value from JSON: `valueType` says the FITS type (as
/// `fixi_doc_header` reports it); without it the JSON type decides.
fn value_of(card: &Map<String, Json>, at: usize) -> Result<Option<Value>, String> {
    let value = card.get("value").unwrap_or(&Json::Null);
    let kind = card.get("valueType").and_then(Json::as_str);
    let bad = |what: &str| format!("card {}: {}", at, what);
    Ok(match (kind, value) {
        (None, Json::Null) => None,
        (Some("undefined"), _) => Some(Value::Undefined),
        (Some("logical"), Json::Bool(b)) | (None, Json::Bool(b)) => Some(Value::Bool(*b)),
        (Some("integer"), v) => Some(Value::Int(v.as_i64().ok_or_else(|| bad("an integer value is expected"))?)),
        (Some("biginteger"), Json::String(s)) => Some(Value::BigInt(s.clone())),
        (Some("real"), v) => Some(Value::Float(v.as_f64().ok_or_else(|| bad("a real value is expected"))?)),
        (Some("complex"), Json::Array(pair)) if pair.len() == 2 => {
            let re = pair[0].as_f64().ok_or_else(|| bad("a complex value is [re, im]"))?;
            let im = pair[1].as_f64().ok_or_else(|| bad("a complex value is [re, im]"))?;
            Some(Value::Complex(re, im))
        }
        (Some("string"), Json::String(s)) | (None, Json::String(s)) => Some(Value::String(s.clone())),
        (None, Json::Number(n)) => Some(match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        }),
        (Some(t), _) => return Err(bad(&format!("value does not match valueType '{}'", t))),
        (None, _) => return Err(bad("unsupported value")),
    })
}

fn edits_of(map: &Map<String, Json>) -> Result<Vec<CardEdit>, String> {
    let cards = map.get("cards").and_then(Json::as_array).ok_or("cards must be an array")?;
    cards
        .iter()
        .enumerate()
        .map(|(at, card)| {
            let card = card.as_object().ok_or_else(|| format!("card {} must be an object", at))?;
            Ok(CardEdit {
                keyword: card.get("keyword").and_then(Json::as_str).unwrap_or("").to_string(),
                value: value_of(card, at)?,
                comment: card.get("comment").and_then(Json::as_str).map(str::to_string),
                original: card.get("original").and_then(Json::as_u64).map(|n| n as usize),
            })
        })
        .collect()
}

fn options_of(map: &Map<String, Json>) -> Result<HeaderEditOptions, String> {
    let checksum = match map.get("checksum").and_then(Json::as_str) {
        None | Some("keep") => ChecksumPolicy::Keep,
        Some("always") => ChecksumPolicy::Always,
        Some("remove") => ChecksumPolicy::Remove,
        Some(other) => return Err(format!("unknown checksum policy '{}' (keep, always, remove)", other)),
    };
    Ok(HeaderEditOptions { checksum })
}

/// The editable cards of HDU `index` (JSON buffer).
#[no_mangle]
pub extern "C" fn fixi_doc_editable_cards(doc: i32, index: usize, err_out: *mut u32) -> i32 {
    clear(err_out);
    DOCS.with(|t| {
        let docs = t.borrow();
        let Some(doc) = docs.get(doc) else {
            return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown document handle {}", doc));
        };
        match doc.editable_cards(index) {
            Ok(cards) => json_buf(&json!({
                "hdu": index,
                "cards": cards.iter().map(|c| {
                    let card = fixi::Card { keyword: c.keyword.clone(), kind: c.kind, value: c.value.clone(), comment: c.comment.clone(), raw: c.raw.clone() };
                    let mut out = card_json(&card);
                    out["position"] = json!(c.position);
                    out["raw"] = json!(c.raw);
                    out
                }).collect::<Vec<_>>(),
            })),
            Err(error) => fail_fixi(err_out, error),
        }
    })
}

/// HDU `index` with its header rebuilt from the cards in the JSON (blob).
#[no_mangle]
pub extern "C" fn fixi_doc_edit_header(doc: i32, index: usize, ptr: *const u8, len: usize, err_out: *mut u32) -> i32 {
    clear(err_out);
    let request = match input(ptr, len).and_then(|m| Ok((edits_of(&m)?, options_of(&m)?))) {
        Ok(r) => r,
        Err(message) => return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message),
    };
    DOCS.with(|t| {
        let docs = t.borrow();
        let Some(doc) = docs.get(doc) else {
            return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown document handle {}", doc));
        };
        match doc.edit_header(index, &request.0, &request.1) {
            Ok(result) => {
                let mut header = Vec::new();
                let parts: Vec<Json> = result
                    .parts
                    .into_iter()
                    .map(|p| match p {
                        Part::Source { start, end } => json!({ "start": start, "end": end }),
                        Part::Bytes(bytes) => {
                            header = bytes;
                            json!({ "header": true })
                        }
                    })
                    .collect();
                let meta = json!({
                    "parts": parts,
                    "length": result.length,
                    "cards": result.cards.iter().filter(|c| c.kind != CardKind::End).map(card_json).collect::<Vec<_>>(),
                    "warnings": warnings_json(&result.warnings),
                });
                new_blob(&meta, header)
            }
            Err(error) => fail_fixi(err_out, error),
        }
    })
}
