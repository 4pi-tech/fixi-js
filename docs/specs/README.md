# fixi-js — improvement specifications

Specifications 1 to 9 are derived from a comparison with the `fitsio` crate
(Rust wrapper around NASA's cfitsio). `fitsio` cannot target the browser
(C dependency), so it is not a replacement; it is used here as a
functional reference and, natively, as a test oracle.

| # | File | Topic | Priority |
|---|------|-------|----------|
| 1 | `01-tile-compressed-images.md` | Read tile-compressed images (fpack, RICE, GZIP, …) | High |
| 2 | `02-blank-keyword.md` | Honour `BLANK` → NaN, propagate NaN everywhere | High |
| 6 | `06-crate-split-and-wasm-abi.md` | Pure Rust library crate + thin WASM binding, no global state | High |
| 3 | `03-native-precision.md` | Return pixels in native type / f64 on request | Medium |
| 4 | `04-header-model.md` | Ordered header model, `CONTINUE`, `HIERARCH`, duplicates | Medium |
| 5 | `05-tables-in-rust.md` | Move BINTABLE/TABLE reading and binning into Rust, drop `new Function` | Medium |
| 7 | `07-partial-reads.md` | Sections, rows, cube planes, without decoding the whole HDU | Medium |
| 8 | `08-fits-writing.md` | Write FITS (image HDUs, headers) | Low (needed later for OASP recipes) |
| 9 | `09-decode-loop-performance.md` | Hoist per-pixel dispatch out of decode loops | Low |
| 10 | `10-bayer-debayering.md` | Detect Bayer (CFA) frames, debayer to RGB (bilinear, superpixel) | Medium |
| 11 | `11-header-editing.md` | Edit an HDU's header in place, data untouched (FITS, then .fz, then XISF) | Medium |
| 12 | `12-exact-wcs.md` | Exact celestial WCS in wcs-lite: projections, SIP, systems | High |
| 13 | `13-all-projections.md` | Every WCSLIB projection, TPV / TNX / ZPX, `Fixi.wcs`, `.Z` input | High |
| 14 | `14-select-rows.md` | Rows of a table filtered (binning's filter language) and sorted | Medium |

## Recommended execution order

1. **Spec 2** — small, self-contained, immediately useful. Can be done on
   the current code base.
2. **Spec 6** — the structural change. Every later spec assumes its crate
   layout and API. Do it before spec 1 so that tile decompression lands
   directly in the new library crate.
3. **Spec 1** — depends on the heap / variable-length-array reader, which
   it introduces and which spec 5 then reuses.
4. Specs 9, 3, 4, 7, 5, 8 in that order (9 is trivial once 6 exists; 3
   and 7 change the image API together; 5 reuses the heap reader from 1;
   8 needs the header model from 4).

Each spec is meant to be one pull request (spec 1 may be two: phase A and
phase B).

## Shared conventions for all specs

- **Do not break the public TypeScript API** (`Fixi.*`, the JS9 adapter
  behaviour, `dist/fixi.js` + `dist/fixi_core.wasm` layout) unless a spec
  says so explicitly. Additive changes are fine.
- **The library crate must stay `#![forbid(unsafe_code)]`** once spec 6
  is done. `unsafe` is only allowed in the WASM binding crate.
- **No new C dependencies** in anything that ships to the browser. Every
  dependency must build for `wasm32-unknown-unknown`.
- **Errors** are typed (`fixi::Error`, see spec 6), never `String`.
  Messages must name the HDU index and the keyword or column involved.
- **Non-fatal anomalies** go into a `warnings: Vec<Warning>` carried by
  the result (introduced in spec 2, formalised in spec 6), never silently
  swallowed, never `eprintln!`.
- **Tests at three levels** for every spec:
  1. Rust unit tests inside the library crate (synthetic inputs built in
     code, as `lib.rs` already does with `make_simple_fits_i16`).
  2. Node tests in `test/` against real fixtures in `test/data/`.
  3. Where relevant, a native cross-check against cfitsio through the
     `fitsio` crate, in a separate crate `rust/fixi-crosscheck`
     (introduced by spec 6, excluded from the WASM build, run in CI with
     `libcfitsio-dev` installed).
- **Fixtures**: keep each new fixture under ~2 MB; document its origin and
  how it was produced in `test/data/README.md`. Generation scripts go in
  `test/data/scripts/`.
- **Versioning**: bump the npm package minor version for each spec
  merged; record the change in a `CHANGELOG.md` (create it with spec 2).
- Reference documents: FITS Standard 4.0
  (https://fits.gsfc.nasa.gov/fits_standard.html), the tiled image
  compression convention (FITS Standard 4.0 §10), XISF 1.0 specification.
