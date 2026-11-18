# Spec 3 — Native pixel types and f64 output

## Context

Every image is converted to `f32` (`decode_image_hdu` pushes
`scaled as f32`, and rewrites `BITPIX` to -32 in the returned header).
Fine for display, lossy for science:

- `BITPIX = -64` loses about 9 significant digits.
- `BITPIX = 32` / `64` integers above 2²⁴ (16 777 216) are rounded.
- `BZERO`/`BSCALE` scaled data computed in f64 is then truncated.

The future shared science library (photometry, spectroscopy, recipes of
the open astronomy science protocol) needs exact values.

Prerequisite: spec 6.

## Goal

`read_image` can return pixels in a caller-chosen representation, while
the JS9 path keeps receiving `Float32Array` exactly as today.

## API

```rust
pub enum OutputType {
    F32,        // default: current behaviour, scaled, BLANK → NaN
    F64,        // scaled in f64, BLANK → NaN
    Native,     // raw stored values, NO scaling, BLANK untouched; type per BITPIX / unsigned convention
}

pub struct ReadOptions { pub output: OutputType, /* spec 7 adds region fields */ }

pub enum PixelData {
    U8(Vec<u8>), I8(Vec<i8>),
    I16(Vec<i16>), U16(Vec<u16>),
    I32(Vec<i32>), U32(Vec<u32>),
    I64(Vec<i64>), U64(Vec<u64>),
    F32(Vec<f32>), F64(Vec<f64>),
}

pub struct Image { pub data: PixelData, /* … */ pub scaling: Option<Scaling> }
pub struct Scaling { pub bzero: f64, pub bscale: f64, pub blank: Option<i64> }
```

### Unsigned convention (`Native` only)

When `BSCALE = 1` (or absent) and:

| `BITPIX` | `BZERO` | Native type |
|---|---|---|
| 8 | -128 | `I8` |
| 16 | 32768 | `U16` |
| 32 | 2147483648 | `U32` |
| 64 | 9223372036854775808 | `U64` |

then return the unsigned/signed type with the offset already applied
exactly (bit flip of the sign bit), and set `scaling = None`. Otherwise
`Native` returns the stored type and the `Scaling` to apply.

Note: `BZERO = 9223372036854775808` does not fit in `i64` and is not
exactly representable as an `f64` either; parse it as an exact integer
(see spec 4 `Value::BigInt`) before comparing.

### XISF

`Native` returns the XISF sample format (`UInt8/16/32`, `Int8/16/32`,
`Float32/64`). XISF has no scaling; `F64` converts losslessly.

## WASM / TypeScript

- `opts` JSON of `fixi_doc_read_image` gains `"output": "f32" | "f64" | "native"`.
- Meta JSON gains `"dtype": "uint16" | "float64" | …` and, for
  `Native`, `"scaling": { "bzero", "bscale", "blank" } | null`.
- `fixi_img_data_ptr` returns a byte pointer; length in bytes; the TS
  side builds the matching typed array (`Uint16Array`, `Float64Array`,
  `BigInt64Array`, `BigUint64Array`, …). Always copy out of WASM memory.
- Public TS: new `Fixi.readImage(source, hdu, { output })` returning
  `{ data: TypedArray, dtype, shape, header, scaling }`. Existing
  `Fixi.extractHDU` unchanged (always f32).
- The returned header for `F32`/`F64` keeps today's rewrite
  (`BITPIX = -32` or `-64`, `FIXI_ORIG_BITPIX`), and removes `BZERO`,
  `BSCALE`, `BLANK` since they have been applied. **Check what JS9 does
  today** with the unchanged `BZERO` in the returned header; if it
  re-applies scaling, that is an existing bug to fix in this spec.

## Analysis functions

`zscale` and `star_metrics` stay f32 internally but gain f64 entry
points (`star_metrics_f64`) that convert once; photometry on `-64` data
should not lose the background level precision. Keep it simple: convert
to f64 internally is acceptable if performance stays within 1.5× of the
f32 path (measure).

## Tests

- Each `BITPIX` × each `OutputType`, synthetic data including extremes
  (`i32::MAX`, `i64::MAX`, 2²⁴ + 1, subnormal floats).
- Unsigned conventions: 4 cases above, values round-trip exactly.
- `BITPIX = -64` value `0.1 + 1e-15`: `F64` exact, `F32` rounded.
- Cross-check with `fitsio` (`read_image` into `Vec<f64>`, `Vec<u16>`,
  etc.).
- Node: typed array classes and lengths are right; `BigInt64Array` for
  64-bit integers.

## Acceptance criteria

- JS9 path byte-identical to before (snapshot test from spec 6).
- No precision loss for `F64` and `Native` on any fixture
  (cross-checked).
