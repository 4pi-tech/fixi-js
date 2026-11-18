# Spec 7 — Partial reads: sections, rows, cube planes

## Context

The whole file is copied into WASM memory, and `read_image` decodes the
whole HDU. For the target workload of the astro-processing browser apps
(dozens of 80 MB files dropped at once), this means peak memory of
roughly file size + decoded size per file, and no way to display a
thumbnail, read one plane of a cube, or one spectrum row cheaply.

`fitsio` reads sections, rows and regions directly. cfitsio does it by
seeking in the file.

Prerequisites: spec 6 and spec 3 (same `ReadOptions`).

## Goal

1. Read a sub-region / subset of an image without decoding the rest.
2. Open a file without loading all of it into WASM memory, when the
   source supports random access (browser `File`/`Blob`, Node file
   handle).

Part 1 is required; part 2 is a separate, optional PR.

## Part 1 — Region reads on an in-memory document

```rust
pub struct ReadOptions {
    pub output: OutputType,                 // spec 3
    pub region: Option<Region>,
    pub stride: Option<Vec<usize>>,         // decimation per axis, default 1
}
pub struct Region { pub start: Vec<usize>, pub end: Vec<usize> }  // 0-based, end exclusive, FITS axis order
```

Helpers:

- `Region::plane(k)` for 3-D cubes (`NAXIS3` index).
- `Region::rows(y0, y1)`.
- `Document::read_thumbnail(index, max_side) -> Image` using stride
  decimation (no averaging in this spec; nearest sample is fine).

Rules:

- Validate bounds; empty region → error.
- Uncompressed images: read only the needed bytes (compute offsets per
  row). `BLANK`, scaling, output type exactly as for a full read.
- Tile-compressed images (spec 1): decompress **only the tiles that
  intersect the region**.
- XISF: compressed blocks must be decompressed whole (format
  constraint); then extract the region. Document this limitation.
- `min`/`max`/`nan_count` computed over the returned region only.
- The returned header updates `NAXISn` and shifts `CRPIXn` by the region
  start (and divides by stride, adjusting `CDELT`/`CD`/`PC` for
  stride ≠ 1) so the WCS stays valid for the sub-image. Add `LTV1/LTV2`
  (IRAF convention) for traceability.

WASM/TS: `opts` JSON gains `region` and `stride`.
`Fixi.readImage(source, hdu, { region, stride, output })`.

## Part 2 — Lazy sources (optional PR)

- New trait in the library: `pub trait ByteSource { fn len(&self) ->
  u64; fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()>; }`
  with an in-memory implementation and a native file implementation.
- `Document::open(source)` scans headers by reading 2880-byte blocks
  only, skipping data units by offset arithmetic.
- In WASM the source is a JS callback (`read_at` imported function that
  reads from a `Blob` synchronously in a Web Worker via
  `FileReaderSync`), or an async design where TS pre-fetches the byte
  ranges Rust asks for. Choose the async pre-fetch design if
  synchronous reads are not available in the main thread; document the
  choice.
- Not applicable to gzip/bzip2-compressed whole files (`.fits.gz`):
  those must still be fully inflated.

## Tests

- Region reads equal the corresponding slice of a full read, for every
  `BITPIX`, every compression codec of spec 1, XISF planar and normal
  storage.
- Cube fixture (small `NAXIS3 = 5` cube) → each plane.
- WCS: pixel→sky of a sub-image pixel equals pixel→sky of the matching
  full-image pixel (use `wcs-lite.ts`) to 1e-9 deg.
- Cross-check: `fitsio` `read_section` / `read_region` gives identical
  values.
- Memory: reading a 64×64 region of a large tile-compressed image
  decompresses only the intersecting tiles (assert via a counter in a
  test build).

## Acceptance criteria

- Part 1 merged with the above tests; JS9 path unchanged.
