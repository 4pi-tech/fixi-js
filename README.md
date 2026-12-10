# fixi-js

`fixi-js` is a library for FITS/XISF handling.

The name stands for:

- `FI`TS
- `XI`SF

This phase implements a real Rust/WASM FITS core and exposes a TypeScript API
for JS9 integration.

## Current Status

- Rust FITS / XISF reader in `rust/fixi`, exposed to JavaScript by the WASM
  binding in `rust/fixi-wasm`.
- TypeScript runtime and JS9 adapter layer are implemented in `src/*.ts`.
- Each source is copied into WASM memory once and parsed once; repeated
  `extractHDU` calls on the same source reuse that document.
- Files can be opened without loading them whole (`Fixi.open(blob)`,
  `Document::open(source)`): headers are read block by block, then each
  read fetches only the bytes it needs (the rows of a region, one
  compressed HDU, one table).
- Partial reads: a box, a cube plane, rows, a decimated thumbnail
  (`Fixi.readImage` options, `ReadOptions::region` / `stride` and
  `Document::read_thumbnail` in Rust). Tile-compressed images decompress
  only the tiles that intersect the region; XISF blocks that are themselves
  compressed must still be inflated whole (a format constraint).
- Pixels can be read in double precision or in their stored type
  (`Fixi.readImage`, `OutputType` in Rust); the JS9 path keeps receiving
  `Float32Array`, unchanged. `computeZscale` / `computeStarMetrics` keep a
  `Float64Array` in double precision.
- FITS files can be written (`Fixi.writeFITS`, `FitsWriter`): a primary
  HDU and image extensions, every pixel type, BZERO / BSCALE / BLANK,
  CHECKSUM / DATASUM; files written from a read image keep its header.
- Headers are an ordered list of cards (`Fixi.getHeader`,
  `Document::header`): comments kept, `CONTINUE` long strings joined,
  `HIERARCH` (ESO) keywords read, integers beyond 64 bits and complex values
  kept exactly. Headers re-render byte for byte.
- Binary and ASCII tables are read in Rust (`Fixi.readTable` /
  `Fixi.readColumn`, `Document::read_table`); event lists are binned there
  too, with filters parsed by a small expression language (no `eval`).
- JS9 compatibility helpers (`configureForJS9`, options normalization, strict checks)
  are provided by `Fixi`.
- Integer FITS pixels equal to `BLANK` are decoded as `NaN` (compared on the
  raw stored value, before `BZERO`/`BSCALE`). Every image result carries
  `blankCount`, `nanCount` and `warnings`; `dmin`/`dmax` are taken over finite
  pixels only and are `NaN` when there is none. NaN pixels are ignored by
  zscale and by star detection.
- Tile-compressed images (fpack, `*.fits.fz`; FITS 4.0 §10) are read like
  any image: `inspectFITS` lists them as `kind: "compressed-image"` with the
  logical `bitpix` / `axes` and a `compression: { type, tile, quantize }`
  entry, and the JS9 adapter picks them by default (fpack output keeps the
  image in HDU 1 behind an empty primary). All codecs of the standard are
  supported: `RICE_1`, `GZIP_1`, `GZIP_2`, `HCOMPRESS_1` (lossless and
  lossy, with or without `SMOOTH`), `PLIO_1` and `NOCOMPRESS`; quantized
  floats with `NO_DITHER`, `SUBTRACTIVE_DITHER_1` and
  `SUBTRACTIVE_DITHER_2`, null pixels (`ZBLANK`), lossless floats
  (`ZQUANTIZ = 'NONE'`, `GZIP_COMPRESSED_DATA`) and `UNCOMPRESSED_DATA`
  tiles. Pixels match cfitsio bit for bit (`npm run test:crosscheck`).
- gzip FITS payloads are decoded directly in `fixi-js`.
- Unix `compress` (`.Z`) FITS payloads are decoded directly in `fixi-js` (pure TypeScript).
- bzip2 FITS payloads support:
  - registered decoders via `Fixi.registerCompressionDecoder("bzip2", fn)` (browser/Node)
  - browser `DecompressionStream("bzip2")` when the runtime provides it
  - Node fallback via system `bzip2`/`bunzip2` command
- FITS `BINTABLE` HDUs are binned to JS9 images with column selection and filters.
- Adapter-native zscale (`computeZscale`) is implemented for JS9 image scaling
  through Rust/WASM with TypeScript fallback.
- XISF parsing is implemented in the same Rust/WASM core and dispatched
  by magic-byte sniffing in `fixi_parse_summary` / `fixi_extract_image`.
  The `Fixi` adapter handles both FITS and XISF inputs without per-format
  plumbing on the consumer side.

XISF support covers:
- monochrome 2D images and multi-image XISF documents
- multi-channel images (`RGB`, `RGBA`, `CIELab`, `CIEXYZ`, `Gray`),
  exposed as one logical HDU per channel; both `Planar` (default) and
  `Normal` (pixel-interleaved) `pixelStorage` modes are supported
- all sample formats (`UInt8`/`16`/`32`, `Int8`/`16`/`32`, `Float32`/`64`)
  with little-endian and big-endian `byteOrder`
- `attachment` data blocks (offset/size in the XISF binary section)
- `inline` and `embedded` data blocks (base64 and hex encodings)
- compression codecs `zlib`, `lz4`/`lz4hc`, `zstd`
- integrity checksums: `sha-1`, `sha-256`, `sha-512`, `sha3-256`, `sha3-512`
  (verified against the on-disk data block bytes — fail-closed)
- `<FITSKeyword>` translation into the synthesised FITS header
- `<Property>` tree pass-through (file-level + per-image scalar properties
  surface in the meta JSON under `properties`)

XISF and FITS share the same WASM ABI (`fixi_parse_summary`,
`fixi_extract_image`); the core dispatches on the input magic bytes.

## Image Quality Metrics

`fixi-js` exposes a fast star detector / HFR / FWHM measurement that
runs against any decoded float image (FITS or XISF). It is intended
for autofocus / focus-quality feedback and basic per-frame QC.

```ts
const metrics = await Fixi.computeStarMetrics(imageFloat32, width, height, {
  sigmaThreshold: 5,    // detection threshold above median (in MAD-derived sigma)
  minSize: 3,           // reject components smaller than this (hot pixels)
  maxSize: 1024,        // reject blobs larger than this (saturated/extended)
  maxRadius: 12,        // aperture radius for centroid + HFR
  maxStarsReturned: 500 // cap on the per-star list
});
// metrics.count, metrics.background, metrics.noise, metrics.threshold
// metrics.hfr / metrics.fwhm / metrics.eccentricity: { median, mean, stddev }
// metrics.stars[]: { x, y, peak, flux, hfr, fwhm, sigmaX, sigmaY, eccentricity }
// metrics.rejectedNaN: candidates dropped for a NaN pixel inside their aperture
// metrics.warnings[]: { code, message }, e.g. too_few_finite_pixels
```

Algorithm: median + MAD background, threshold = bg + sigma * 1.4826 * MAD,
8-connected component labeling, flux-weighted centroid, second-moment
FWHM (`2*sqrt(2*ln(2)) * sigma`), and HFR via radial flux profile
interpolated to the half-flux radius.

## FITS Compliance

`fixi-js` supports two compliance modes:

- `strict` (default): validates primary HDU and core header semantics (`SIMPLE`, `BITPIX`, `NAXIS`, `NAXISn`, extension structure).
- `compat`: permissive mode for legacy workflows.

## API

Global/browser object and CommonJS export: `Fixi`

- `Fixi.init(options)`
- `Fixi.ready()`
- `Fixi.inspectFITS(source, options)`
- `Fixi.extractHDU(source, hduIndex, options)`: a JS9 HDU, pixels as
  `Float32Array`
- `Fixi.readImage(source, hduIndex?, { output })`: pixels as a typed array.
  `output: "f32"` (default) gives physical values as `Float32Array`;
  `"f64"` as `Float64Array` (no precision lost for `BITPIX` -64, 32, 64);
  `"native"` the stored values in their own type (`Uint16Array` for the
  unsigned 16-bit convention, `Int32Array`, `BigInt64Array` /
  `BigUint64Array` for `BITPIX = 64`, the XISF sample format, ...), with
  `scaling: { bzero, bscale, blank }` saying what is left to apply.
  `hduIndex` omitted: the first image HDU. `region: { start, end }`
  (0-based, end exclusive, NAXIS1 first; `null` ends mean "to the end"),
  `stride: [...]` and `thumbnail: maxSide` read part of the image: only the
  needed bytes, or tiles of a compressed image, are decoded, and the
  returned header's `NAXISn`, WCS and `LTV` / `LTM` describe that part.
- `Fixi.open(source)`: a document read lazily from a `Blob` / `File`, a
  byte array or `{ size, read(start, end) }` (a promise of those bytes).
  `doc.hdus`, `doc.readImage(hdu, options)`, `doc.getHeader(hdu)`,
  `doc.readTable(hdu)`, `doc.readColumn(hdu, column, options)`,
  `doc.close()`; results as from the functions below. Only the needed
  byte ranges are read (asynchronously, merged when close). XISF files are
  read whole; gzip / bzip2 / `.Z` files are refused (inflate them first).
- `Fixi.writeFITS(hdus, { warnings })`: a FITS file as a `Uint8Array`.
  Each HDU is `{ header, data, shape, bitpix, scaling, blank, checksum }`;
  the first is the primary HDU (empty without `data`), the others image
  extensions. `data` is a typed array (its type gives `BITPIX`: a
  `Uint16Array` is written as 16 with `BZERO = 32768`); `header` is cards
  (as `getHeader` returns them), card lines or a flat object. A
  `Fixi.readImage` result is a valid HDU as it is:
  `Fixi.writeFITS([await Fixi.readImage(file, 0, { output: "native" })])`.
  `bitpix` with `scaling: { bzero, bscale }` and `blank` converts floats
  to integers (NaN needs `blank`). The writer sets the structural keywords,
  BZERO / BSCALE / BLANK and CHECKSUM / DATASUM itself.
- `Fixi.getHeader(source, hduIndex)`: the header cards in file order,
  `[{ keyword, kind, value, valueType, comment }]`. `kind` is `value`,
  `hierarch` (keyword without the `HIERARCH` prefix, e.g.
  `"ESO DET CHIP NAME"`) or `commentary` (`HISTORY`, `COMMENT`, blank;
  text in `comment`). `CONTINUE` strings are joined. `valueType`:
  `logical`, `integer`, `biginteger` (value is the exact text), `real`,
  `complex` (`[re, im]`), `string`, `undefined`. For a tile-compressed
  image, the image's header.
- `Fixi.readTable(source, hduIndex)`: a table's kind, row count and
  columns (name, `TFORM`, repeat, `TDIM`, unit, scaling, `TNULL`, ...).
- `Fixi.readColumn(source, hduIndex, column, { start, end, scaling })`: one
  column (name or 1-based index) as a typed array matching its type
  (`Int16Array`, `Float64Array`, `BigInt64Array`, ...; logical and bit
  columns as `Uint8Array`, complex as interleaved pairs, strings and
  variable-length arrays as arrays). `TSCAL` / `TZERO` and `TNULL` are
  applied unless `scaling: false`.
- Event filters (the JS9 `filter` option) accept `+ - * / %`, comparisons,
  `&& || !`, `Math.` functions, column names and `col=lo:hi` ranges; `=` is
  equality.
- `Fixi.createRustWasmAdapter()`
- `Fixi.configureForJS9(adapter, cfg)`
- `Fixi.registerCompressionDecoder(name, decoderFn)`
- `Fixi.unregisterCompressionDecoder(name)`
- `Fixi.getCompressionDecoder(name)`
- `Fixi.buildJS9Options(globalOpts, userFits)`
- `Fixi.normalizeRequestOptions(opts)`
- `Fixi.validateHDU(hdu, mode)`

## Layout

- `src/*.ts`: TypeScript implementation (WASM loader + adapter + API).
- `dist/fixi.js`: JS API consumed by JS9.
- `dist/fixi_core.wasm`: Rust/WASM runtime artifact.
- `rust/`: Cargo workspace.
  - `rust/fixi`: pure Rust library (`#![forbid(unsafe_code)]`, no global
    state, no JSON). `Document::from_bytes` parses a FITS or XISF file once;
    `read_image` decodes an HDU into an `Image`; `zscale` and `star_metrics`
    analyse `f32` pixels. Typed `Error`, non-fatal `Warning`s. Features:
    `xisf`, `analysis` (both default), `serde`. Usable natively.
  - `rust/fixi-wasm`: the WASM binding (`fixi_core.wasm`). Owns all `unsafe`
    and all JSON. Handle-based C ABI: a file is handed over once
    (`fixi_doc_open`) and queried many times (`fixi_doc_summary`,
    `fixi_doc_read_image`, `fixi_img_*`); results and errors come back in
    buffer handles (`fixi_buf_*`); `fixi_zscale` / `fixi_star_metrics` run
    directly on an image's pixels in WASM memory.
  - `rust/fixi-crosscheck`: native tests comparing `fixi` with cfitsio
    (through the `fitsio` crate). Not part of the default build.
- `test`: API and fixture tests; `test/data/snapshots` freezes the JSON
  shapes the WASM core emits.
- `test/data`: real FITS/XISF fixtures.

## Build

```sh
npm run build
```

`dist/fixi_core.wasm` is built with WebAssembly SIMD, which needs Chrome
91+, Firefox 89+, Safari 16.4+ (iOS 16.4+) or Node 16.4+. For older
runtimes, `npm run build:wasm:scalar` builds the same code without SIMD
(integer images then decode about 3x slower).

## Benchmark

```sh
npm run bench
```

Decodes synthetic 4096 x 4096 images in WASM; `cargo bench -p fixi` does the
same natively. Results in `test/bench/RESULTS.md`.

## Test

```sh
npm test
```

Cross-check against cfitsio (needs `libcfitsio`, e.g. `brew install cfitsio`
or `apt-get install libcfitsio-dev`):

```sh
npm run test:crosscheck
```

## Publishing

Published publicly as `@4pi-tech/fixi-js` on npmjs.com.

- workflow: `.github/workflows/publish.yml`
- trigger: git tags matching `v*`
- registry: npmjs.com (`https://registry.npmjs.org`), through npm trusted
  publishing (GitHub OIDC): no token is stored. The trusted publisher is set
  in the package settings on npmjs.com (`4pi-tech` / `fixi-js` /
  `publish.yml`).

## References

- FITS standard material: https://fits.gsfc.nasa.gov
- XISF specification: https://pixinsight.com/doc/docs/XISF-1.0-spec/XISF-1.0-spec.html

## Licence

MIT, Copyright (c) 2026 4Pi Technologies. See [LICENSE](LICENSE). The code
translated from cfitsio, listed below, stays under cfitsio's own notice.

## Third-party code

Translated from cfitsio, in `rust/fixi/src/fits/tiled/`:

- `rice.rs`: the Rice decoder of `ricecomp.c` (R. White);
- `hcompress.rs`: the H-compress decoder of `fits_hdecompress.c` (R. White,
  STScI; Copyright (c) 1993 Association of Universities for Research in
  Astronomy, produced under NASA contract NAS5-26555);
- `plio.rs`: the IRAF pixel-list decoder `pl_l2pi` of `pliocomp.c`
  (D. Tody, NRAO);
- `dither.rs` follows the dithering sequence of `imcompress.c`.

cfitsio is distributed under this notice:

> Copyright (Unpublished--all rights reserved under the copyright laws of
> the United States), U.S. Government as represented by the Administrator
> of the National Aeronautics and Space Administration. No copyright is
> claimed in the United States under Title 17, U.S. Code.
>
> Permission to freely use, copy, modify, and distribute this software and
> its documentation without fee is hereby granted, provided that this
> copyright notice and disclaimer of warranty appears in all copies.
>
> DISCLAIMER: THE SOFTWARE IS PROVIDED 'AS IS' WITHOUT ANY WARRANTY OF ANY
> KIND, EITHER EXPRESSED, IMPLIED, OR STATUTORY, INCLUDING, BUT NOT LIMITED
> TO, ANY WARRANTY THAT THE SOFTWARE WILL CONFORM TO SPECIFICATIONS, ANY
> IMPLIED WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE,
> AND FREEDOM FROM INFRINGEMENT, AND ANY WARRANTY THAT THE DOCUMENTATION
> WILL CONFORM TO THE SOFTWARE, OR ANY WARRANTY THAT THE SOFTWARE WILL BE
> ERROR FREE. IN NO EVENT SHALL NASA BE LIABLE FOR ANY DAMAGES, INCLUDING,
> BUT NOT LIMITED TO, DIRECT, INDIRECT, SPECIAL OR CONSEQUENTIAL DAMAGES,
> ARISING OUT OF, RESULTING FROM, OR IN ANY WAY CONNECTED WITH THIS
> SOFTWARE, WHETHER OR NOT BASED UPON WARRANTY, CONTRACT, TORT, OR
> OTHERWISE, WHETHER OR NOT INJURY WAS SUSTAINED BY PERSONS OR PROPERTY OR
> OTHERWISE, AND WHETHER OR NOT LOSS WAS SUSTAINED FROM, OR AROSE OUT OF
> THE RESULTS OF, OR USE OF, THE SOFTWARE OR SERVICES PROVIDED HEREUNDER.
