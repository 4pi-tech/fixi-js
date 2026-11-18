# Spec 8 — Writing FITS

## Context

fixi only reads. The recipes of the open astronomy science protocol will
produce calibrated frames, stacks, extracted spectra: they must be saved
as standard FITS, in the browser, without a server. `fitsio` (through
cfitsio) writes images, tables and headers.

Prerequisites: spec 4 (header model and card serialisation), spec 3
(typed pixel data). Tables writing is out of scope for this spec.

## Goal

Produce valid FITS files containing one primary HDU and any number of
image extensions, with full control of headers.

## API

```rust
pub struct FitsWriter { /* Vec<u8> output */ }

impl FitsWriter {
    pub fn new() -> Self;
    pub fn add_image(&mut self, header: &Header, data: &PixelData, opts: &WriteImageOptions) -> Result<(), Error>;
    pub fn add_empty_primary(&mut self, header: &Header) -> Result<(), Error>;
    pub fn finish(self) -> Result<Vec<u8>, Error>;
}

pub struct WriteImageOptions {
    pub bitpix: Option<i32>,           // default from PixelData type
    pub scaling: Option<(f64, f64)>,   // BZERO, BSCALE when writing floats as integers
    pub blank: Option<i64>,            // NaN → BLANK when writing integer BITPIX
    pub checksum: bool,                // write CHECKSUM / DATASUM (default true)
}
```

Rules:

- The writer owns structural keywords: it sets `SIMPLE`/`XTENSION`,
  `BITPIX`, `NAXIS`, `NAXISn`, `EXTEND`, `PCOUNT`, `GCOUNT` in the
  mandatory order, and removes any user-provided copies (warning if they
  conflict with the data).
- Unsigned types written with the standard `BZERO` offsets (spec 3
  table); `U64` uses `BZERO = 9223372036854775808` written as an exact
  integer.
- NaN in float data written as IEEE NaN. NaN in data written to an
  integer `BITPIX` requires `blank`, otherwise error.
- Cards serialised per spec 4: fixed format for numbers where possible,
  `CONTINUE` for strings over 68 characters, `HIERARCH` for long or
  spaced keywords, `''` escaping.
- Header and data padded to 2880-byte blocks (spaces for header, zeros
  for data).
- `CHECKSUM`/`DATASUM` per the FITS checksum convention (ones'
  complement 32-bit sum, ASCII encoding); provide a matching
  `verify_checksum` on read and report mismatches as a warning.
- Optionally (later): tile-compressed output with `RICE_1` / `GZIP_2`,
  reusing spec 1 code in reverse. Not in this spec.

WASM/TS: `Fixi.writeFITS([{ header, data, options }]) → Uint8Array`,
`header` given as `headerCards` (spec 4 shape) or a flat object.

## Tests

- Round trip: read every image fixture, write it, read it back → same
  header values and identical pixels.
- cfitsio validation: `fixi-crosscheck` opens every written file with
  `fitsio` and reads all keys and pixels; also run `fitsverify` (from
  cfitsio / HEASARC) in CI on the written files and fail on errors.
- Checksum: written files verify with cfitsio's checksum verification.
- Edge cases: 1×1 image, empty primary + 3 extensions, `U16`, `U64`,
  NaN with and without `blank`, 200-character string keyword,
  `HIERARCH ESO …` keyword.

## Acceptance criteria

- `fitsverify` reports zero errors on all written files.
- Round-trip test green on all fixtures.
