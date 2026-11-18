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
- JS9 compatibility helpers (`configureForJS9`, options normalization, strict checks)
  are provided by `Fixi`.
- Integer FITS pixels equal to `BLANK` are decoded as `NaN` (compared on the
  raw stored value, before `BZERO`/`BSCALE`). Every image result carries
  `blankCount`, `nanCount` and `warnings`; `dmin`/`dmax` are taken over finite
  pixels only and are `NaN` when there is none. NaN pixels are ignored by
  zscale and by star detection.
- gzip FITS payloads are decoded directly in `fixi-js`.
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
- `Fixi.extractHDU(source, hduIndex, options)`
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

This package is configured for restricted publishing under `@onekiloparsec`.

- workflow: `.github/workflows/publish.yml`
- trigger: git tags matching `v*`
- registry: GitHub Packages (`https://npm.pkg.github.com`)

## References

- FITS standard material: https://fits.gsfc.nasa.gov
- XISF specification: https://pixinsight.com/doc/docs/XISF-1.0-spec/XISF-1.0-spec.html
