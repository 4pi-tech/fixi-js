//! Table exports (spec 5): column layout, typed columns, event binning;
//! rows selected and sorted (spec 14).

use fixi::table::{
    bin_events, select_rows, BinOptions, ColumnData, ColumnInfo, ColumnReadOptions, ColumnRef,
    SelectOptions, TableKind,
};
use serde_json::{json, Map, Value as Json};

use super::{
    clear, fail, fail_fixi, json_buf, new_blob, num, value_json, warnings_json, DOCS,
    ERR_INVALID_ARGUMENT, ERR_INVALID_HANDLE,
};

fn options(opts_ptr: *const u8, opts_len: usize) -> Result<Map<String, Json>, String> {
    if opts_len == 0 {
        return Ok(Map::new());
    }
    if opts_ptr.is_null() {
        return Err("options pointer is null".to_string());
    }
    // SAFETY: the caller wrote `opts_len` bytes at `opts_ptr`.
    let raw = unsafe { std::slice::from_raw_parts(opts_ptr, opts_len) };
    serde_json::from_slice(raw).map_err(|_| "options must be a JSON object".to_string())
}

fn kind_name(kind: TableKind) -> &'static str {
    match kind {
        TableKind::Binary => "binary",
        TableKind::Ascii => "ascii",
    }
}

fn column_json(c: &ColumnInfo) -> Json {
    json!({
        "name": c.name,
        "index": c.index,
        "tform": c.tform,
        "code": c.code.to_string(),
        "element": c.element.map(|e| e.to_string()),
        "repeat": c.repeat,
        "dims": c.dims,
        "unit": c.unit,
        "tscal": num(c.tscal),
        "tzero": num(c.tzero),
        "tnull": c.tnull.map(|v| v.to_string()),
        "tnullText": c.tnull_text,
        "variableLength": c.variable_length,
        "offset": c.offset,
        "width": c.width,
        "min": c.min.map(num),
        "max": c.max.map(num),
    })
}

/// The layout of the table in HDU `index`, as a JSON buffer:
/// `{hdu, kind, nrows, rowWidth, columns: [...], warnings}`.
#[no_mangle]
pub extern "C" fn fixi_doc_read_table(doc: i32, index: usize, err_out: *mut u32) -> i32 {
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
        match doc.read_table(index) {
            Ok(table) => json_buf(&json!({
                "hdu": table.hdu,
                "kind": kind_name(table.kind),
                "nrows": table.nrows,
                "rowWidth": table.row_width,
                "columns": table.columns.iter().map(column_json).collect::<Vec<_>>(),
                "warnings": warnings_json(&table.warnings),
            })),
            Err(error) => fail_fixi(err_out, error),
        }
    })
}

/// Values for JSON (bools, strings, variable-length rows). 64-bit integers
/// beyond 2^53 lose precision there; fixed columns of them go binary.
fn values_json(data: &ColumnData) -> Json {
    match data {
        ColumnData::Bool(v) => json!(v),
        ColumnData::Bit(v) | ColumnData::U8(v) => json!(v),
        ColumnData::I8(v) => json!(v),
        ColumnData::I16(v) => json!(v),
        ColumnData::U16(v) => json!(v),
        ColumnData::I32(v) => json!(v),
        ColumnData::U32(v) => json!(v),
        ColumnData::I64(v) => json!(v),
        ColumnData::U64(v) => json!(v),
        ColumnData::F32(v) => Json::Array(v.iter().map(|&x| num(x as f64)).collect()),
        ColumnData::F64(v) => Json::Array(v.iter().map(|&x| num(x)).collect()),
        ColumnData::C32(v) => Json::Array(
            v.iter()
                .map(|&(a, b)| json!([num(a as f64), num(b as f64)]))
                .collect(),
        ),
        ColumnData::C64(v) => {
            Json::Array(v.iter().map(|&(a, b)| json!([num(a), num(b)])).collect())
        }
        ColumnData::Str(v) => json!(v),
        ColumnData::VarLen(rows) => Json::Array(rows.iter().map(values_json).collect()),
    }
}

/// Native-endian bytes of a numeric column; `None` for the JSON kinds.
fn column_bytes(data: &ColumnData) -> Option<Vec<u8>> {
    fn bytes<T: Copy, const N: usize>(v: &[T], f: impl Fn(T) -> [u8; N]) -> Vec<u8> {
        v.iter().flat_map(|&x| f(x)).collect()
    }
    Some(match data {
        ColumnData::Bit(v) | ColumnData::U8(v) => v.clone(),
        ColumnData::I8(v) => bytes(v, i8::to_ne_bytes),
        ColumnData::I16(v) => bytes(v, i16::to_ne_bytes),
        ColumnData::U16(v) => bytes(v, u16::to_ne_bytes),
        ColumnData::I32(v) => bytes(v, i32::to_ne_bytes),
        ColumnData::U32(v) => bytes(v, u32::to_ne_bytes),
        ColumnData::I64(v) => bytes(v, i64::to_ne_bytes),
        ColumnData::U64(v) => bytes(v, u64::to_ne_bytes),
        ColumnData::F32(v) => bytes(v, f32::to_ne_bytes),
        ColumnData::F64(v) => bytes(v, f64::to_ne_bytes),
        ColumnData::C32(v) => v
            .iter()
            .flat_map(|&(a, b)| [a.to_ne_bytes(), b.to_ne_bytes()].concat())
            .collect(),
        ColumnData::C64(v) => v
            .iter()
            .flat_map(|&(a, b)| [a.to_ne_bytes(), b.to_ne_bytes()].concat())
            .collect(),
        ColumnData::Bool(_) | ColumnData::Str(_) | ColumnData::VarLen(_) => return None,
    })
}

/// Reads a column: options `{"column": name | number, "start", "end",
/// "scaling": bool}`. A blob: numeric columns as native-endian bytes
/// (`dtype` in the metadata; complex as interleaved pairs), bools, strings
/// and variable-length rows as `values` in the metadata.
#[no_mangle]
pub extern "C" fn fixi_doc_read_column(
    doc: i32,
    index: usize,
    opts_ptr: *const u8,
    opts_len: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let opts = match options(opts_ptr, opts_len) {
        Ok(o) => o,
        Err(message) => return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message),
    };
    DOCS.with(|t| {
        let docs = t.borrow();
        let Some(doc) = docs.get(doc) else {
            return fail(err_out, ERR_INVALID_HANDLE, "invalid_handle", format!("unknown document handle {}", doc));
        };
        let table = match doc.read_table(index) {
            Ok(t) => t,
            Err(error) => return fail_fixi(err_out, error),
        };
        let column = match opts.get("column") {
            Some(Json::String(name)) => ColumnRef::Name(name),
            Some(n) if n.as_u64().is_some() => ColumnRef::Index(n.as_u64().unwrap_or(0) as usize),
            _ => {
                return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", "column must be a name or a number".to_string())
            }
        };
        let row = |key: &str, default: usize| match opts.get(key) {
            None | Some(Json::Null) => Some(default),
            Some(v) => v.as_u64().map(|n| n as usize),
        };
        let (Some(start), Some(end)) = (row("start", 0), row("end", table.nrows)) else {
            return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", "start / end must be row numbers".to_string());
        };
        let read = ColumnReadOptions {
            apply_scaling: opts.get("scaling").and_then(Json::as_bool).unwrap_or(true),
        };
        let data = match table.column(column, start..end, &read) {
            Ok(d) => d,
            Err(error) => return fail_fixi(err_out, error),
        };
        let col = table.columns[table.find(column).unwrap_or(0)].name.clone();
        let mut meta = json!({ "column": col, "dtype": data.dtype(), "length": data.len(), "start": start, "end": end });
        let payload = match column_bytes(&data) {
            Some(bytes) => bytes,
            None => {
                meta["values"] = values_json(&data);
                Vec::new()
            }
        };
        new_blob(&meta, payload)
    })
}

/// JavaScript's `toFiniteNumber`: absent, null, "" -> None; else Number(v)
/// when finite.
fn to_finite(v: Option<&Json>) -> Option<f64> {
    let n = match v? {
        Json::Null => return None,
        Json::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Json::Number(n) => n.as_f64()?,
        Json::String(s) if s.is_empty() => return None,
        // JS9 passes numbers, or plain numeric strings ("2", " 4096 ").
        Json::String(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// JavaScript's `String(v || "")`.
fn text_or_empty(v: Option<&Json>) -> String {
    match v {
        None | Some(Json::Null) | Some(Json::Bool(false)) => String::new(),
        Some(Json::String(s)) => s.clone(),
        Some(Json::Number(n)) if n.as_f64() == Some(0.0) => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Type name and element size as fixi's TypeScript reported them in
/// `hdu.table` (JS9 shows them).
fn ts_type(c: &ColumnInfo, kind: TableKind) -> (&'static str, usize) {
    if kind == TableKind::Ascii {
        return if c.code == 'A' {
            ("Char", 1)
        } else {
            ("Float64", c.width)
        };
    }
    match c.code {
        'L' | 'B' => ("UChar", 1),
        'X' => ("BITS", 1),
        'I' => ("Int16", 2),
        'J' => ("Int32", 4),
        'K' => ("Int64", 8),
        'A' => ("Char", 1),
        'E' => ("Float32", 4),
        'D' => ("Float64", 8),
        'C' => ("Complex64", 8),
        'M' => ("Complex128", 16),
        'P' => ("Pointer32", 8),
        'Q' => ("Pointer64", 16),
        _ => ("Unknown", 1),
    }
}

/// Bins the events of table HDU `index` for JS9. Options: the JS9 request
/// `{bin, xdim, ydim, xcen, ycen, filter, columns, binMode}` and
/// `defaults: {bin, xdim, ydim, binMode}`, resolved as fixi's TypeScript
/// did. A blob: the Int32 image, and `{nx, ny, dmin, dmax, head, cards,
/// table}` in the metadata.
#[no_mangle]
pub extern "C" fn fixi_doc_bin_table(
    doc: i32,
    index: usize,
    opts_ptr: *const u8,
    opts_len: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let req = match options(opts_ptr, opts_len) {
        Ok(o) => o,
        Err(message) => return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message),
    };
    let empty = Map::new();
    let defaults = req
        .get("defaults")
        .and_then(Json::as_object)
        .unwrap_or(&empty);

    // parseBinValue
    let default_bin = to_finite(defaults.get("bin"))
        .filter(|&b| b != 0.0)
        .unwrap_or(1.0);
    let mut bin = match to_finite(req.get("bin")) {
        None | Some(0.0) => default_bin,
        Some(b) => b,
    };
    if !(bin != 0.0 && bin.is_finite()) {
        bin = 1.0;
    }
    if bin < 0.0 {
        bin = 1.0 / bin.abs();
    }
    if !(bin.is_finite() && bin > 0.0) {
        bin = 1.0;
    }
    let dim = |key: &str| {
        let base = to_finite(req.get(key)).filter(|&v| v > 0.0);
        let default = to_finite(defaults.get(key))
            .filter(|&v| v != 0.0)
            .unwrap_or(4096.0);
        base.unwrap_or(default)
    };
    let (xdim, ydim) = (dim("xdim"), dim("ydim"));
    let filter = text_or_empty(req.get("filter")).trim().to_string();
    let columns = text_or_empty(req.get("columns")).trim().to_string();
    let mut bin_mode = text_or_empty(req.get("binMode"));
    if bin_mode.is_empty() {
        bin_mode = text_or_empty(defaults.get("binMode"));
    }
    if bin_mode.is_empty() {
        bin_mode = "s".to_string();
    }
    let opts = BinOptions {
        columns: (!columns.is_empty()).then(|| columns.clone()),
        bin,
        dims: (xdim, ydim),
        center: (to_finite(req.get("xcen")), to_finite(req.get("ycen"))),
        filter: (!filter.is_empty()).then(|| filter.clone()),
    };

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
        let table = match doc.read_table(index) {
            Ok(t) => t,
            Err(error) => return fail_fixi(err_out, error),
        };
        let binned = match bin_events(&table, &opts) {
            Ok(b) => b,
            Err(error) => return fail_fixi(err_out, error),
        };

        // hdu.table, as the TypeScript built it.
        let mut meta = Map::new();
        let raw = |key: String| table.header.get(&key).map(value_json);
        for c in &table.columns {
            let (type_name, size) = ts_type(c, table.kind);
            let mut col = Map::new();
            col.insert("type".into(), json!(type_name));
            col.insert("size".into(), json!(size));
            col.insert("width".into(), json!(c.width));
            col.insert("rept".into(), json!(c.repeat));
            col.insert("offs".into(), json!(c.offset));
            for (key, prefix) in [
                ("unit", "TUNIT"),
                ("disp", "TDISP"),
                ("zero", "TZERO"),
                ("scale", "TSCAL"),
            ] {
                if let Some(v) = raw(format!("{}{}", prefix, c.index)) {
                    col.insert(key.into(), v);
                }
            }
            col.insert("min".into(), c.min.map_or(Json::Null, num));
            col.insert("max".into(), c.max.map_or(Json::Null, num));
            col.insert("ith".into(), json!(c.index));
            meta.insert(c.name.clone(), Json::Object(col));
        }
        let (x, y) = (&table.columns[binned.x].name, &table.columns[binned.y].name);
        let (xcen, ycen) = binned.center;
        for (k, v) in [
            ("width", json!(table.row_width)),
            ("length", json!(table.nrows)),
            ("bin", num(bin)),
            ("binMode", json!(bin_mode)),
            ("filter", json!(filter)),
            (
                "columns",
                json!(if columns.is_empty() {
                    format!("{} {}", x, y)
                } else {
                    columns.clone()
                }),
            ),
            ("xcol", json!(x)),
            ("ycol", json!(y)),
            ("nx", json!(binned.nx)),
            ("ny", json!(binned.ny)),
            ("cx", num(xcen)),
            ("cy", num(ycen)),
            ("xdim", num(xdim)),
            ("ydim", num(ydim)),
            ("xcen", num(xcen)),
            ("ycen", num(ycen)),
        ] {
            meta.insert(k.into(), v);
        }
        let head: Map<String, Json> = binned
            .header
            .iter()
            .map(|(k, v)| (k.clone(), value_json(v)))
            .collect();
        let info = json!({
            "nx": binned.nx,
            "ny": binned.ny,
            "dmin": binned.dmin,
            "dmax": binned.dmax,
            "head": head,
            "cards": binned.cards,
            "table": meta,
        });
        let data: Vec<u8> = binned.data.iter().flat_map(|v| v.to_ne_bytes()).collect();
        new_blob(&info, data)
    })
}

/// The rows of table HDU `index` that pass `filter`, sorted on `sort`
/// (`descending` for largest first): `{filter, sort, descending}`. A blob:
/// the row numbers (from 0) as little-endian u32, and `{count, total}` in
/// the metadata.
#[no_mangle]
pub extern "C" fn fixi_doc_select_rows(
    doc: i32,
    index: usize,
    opts_ptr: *const u8,
    opts_len: usize,
    err_out: *mut u32,
) -> i32 {
    clear(err_out);
    let req = match options(opts_ptr, opts_len) {
        Ok(o) => o,
        Err(message) => return fail(err_out, ERR_INVALID_ARGUMENT, "invalid_argument", message),
    };
    let text = |key: &str| match req.get(key) {
        Some(Json::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(Json::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    let opts = SelectOptions {
        filter: text("filter"),
        sort: text("sort"),
        descending: req.get("descending").and_then(Json::as_bool).unwrap_or(false),
    };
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
        let table = match doc.read_table(index) {
            Ok(t) => t,
            Err(error) => return fail_fixi(err_out, error),
        };
        let rows = match select_rows(&table, &opts) {
            Ok(r) => r,
            Err(error) => return fail_fixi(err_out, error),
        };
        let data: Vec<u8> = rows.iter().flat_map(|r| r.to_le_bytes()).collect();
        new_blob(&json!({ "count": rows.len(), "total": table.nrows }), data)
    })
}
