# fixi-js

`fixi-js` is a library for FITS/XISF handling.

The name stands for:

- `FI`TS
- `XI`SF

This phase implements a real Rust/WASM FITS core and exposes a TypeScript API
for JS9 integration.

## Current Status

- Rust/WASM FITS parser and image extractor are implemented in `rust/fixi-core`.
- TypeScript runtime and JS9 adapter layer are implemented in `src/*.ts`.
- JS9 compatibility helpers (`configureForJS9`, options normalization, strict checks)
  are provided by `Fixi`.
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

XISF (basic, v1) supports:
- monochrome 2D images (single `<Image>` element, `colorSpace="Gray"`)
- `attachment` data blocks (offset/size in the XISF binary section)
- compression codecs `zlib`, `lz4`/`lz4hc`, `zstd`
- `<FITSKeyword>` translation into the synthesised FITS header

Out of scope for v1: multi-channel/RGB XISF, multi-image files,
embedded/inline data blocks, checksum verification.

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
- `rust/fixi-core`: Rust crate implementing FITS parsing/decoding.
- `test`: API and fixture tests.
- `test/data`: real FITS/XISF fixtures.

## Build

```sh
npm run build
```

## Test

```sh
npm test
```

## Publishing

This package is configured for restricted publishing under `@onekiloparsec`.

- workflow: `.github/workflows/publish.yml`
- trigger: git tags matching `v*`
- registry: GitHub Packages (`https://npm.pkg.github.com`)

## References

- FITS standard material: https://fits.gsfc.nasa.gov
- XISF specification: https://pixinsight.com/doc/docs/XISF-1.0-spec/XISF-1.0-spec.html
