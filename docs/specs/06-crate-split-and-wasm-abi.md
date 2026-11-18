# Spec 6 — Split into a pure Rust library and a thin WASM binding

## Context

Today `rust/fixi-core` is a single `cdylib`+`rlib` crate whose real
interface is the C ABI in `lib.rs`:

- Results are passed through **global mutable state** (`LAST_JSON`,
  `LAST_IMAGE`, `LAST_ERROR` behind `Mutex`es). Every call overwrites the
  previous result; nothing is reentrant; a caller that forgets to copy
  `fixi_last_image` before the next call silently reads another image.
- Metadata is **JSON assembled by hand** with `format!` and a custom
  `escape_json` (in `fits.rs`, `xisf.rs`, `photometry.rs`, `lib.rs`).
- Errors are `String`s.
- `fixi_extract_image` **re-parses the whole file** on every call (and
  the TS side copies the whole file into WASM memory each time through
  `withInputBuffer`). For a 50 × 80 MB workload this means repeated
  80 MB copies and header scans.
- Internal types are `pub(crate)`, so nothing is reusable from another
  Rust crate (the future shared science library behind the two
  "astro-processing" browser apps, native tools, tests against cfitsio).

## Goal

1. A **pure Rust library crate** with a typed, documented, safe public
   API, usable natively and from WASM, with no JSON and no global state.
2. A **thin WASM binding crate** that owns all `unsafe`, all
   serialisation and the memory handoff to JavaScript.
3. **Handle-based** WASM ABI: a file is opened once, kept in WASM memory,
   and queried many times. No "last result" globals.
4. TypeScript public API (`Fixi.*`) unchanged for consumers; only
   `src/wasm-loader.ts` (and its direct callers) change.

## Decision: keep a hand-written C ABI, not `wasm-bindgen`

`wasm-bindgen` was considered. Rejected for now because:

- `dist/fixi.js` is consumed as a classic browser global by JS9 **and**
  as CommonJS in Node; `wasm-bindgen` would need two targets
  (`no-modules` and `nodejs`) and two glue files, and would replace the
  existing loader (`wasm-loader.ts`) which already handles browser,
  Node, streaming instantiation and `baseURL` resolution.
- The ABI surface is small (≈15 functions). A clean hand-written ABI with
  handles is less moving parts than a bindgen toolchain.

Revisit if the API grows past ~40 exported functions or if we need to
pass rich objects (closures, JS callbacks) across the boundary.

## Target layout

```
rust/
  Cargo.toml                 # [workspace], members = fixi, fixi-wasm
                             # fixi-crosscheck listed but excluded from default-members
  fixi/                      # library crate (rename of fixi-core's logic)
    Cargo.toml               # crate-type = ["rlib"]
    src/
      lib.rs                 # #![forbid(unsafe_code)], re-exports, docs
      error.rs               # Error, Warning
      document.rs            # Document, Format, open/parse
      header.rs              # Header, Card, Value (spec 4 extends it)
      hdu.rs                 # Hdu, HduKind
      image.rs               # Image, ReadOptions (spec 3/7 extend it)
      fits/                  # mod.rs, parse.rs, image.rs (moved from fits.rs)
      xisf/                  # moved from xisf.rs
      compression/           # moved from compression.rs
      analysis/
        zscale.rs
        photometry.rs
  fixi-wasm/                 # binding crate
    Cargo.toml               # crate-type = ["cdylib"]; depends on fixi, serde, serde_json
    src/lib.rs               # all extern "C" fns, handle tables, JSON
  fixi-crosscheck/           # native-only tests against cfitsio via the fitsio crate
    Cargo.toml               # publish = false; dev-deps: fixi, fitsio
    tests/*.rs
```

`npm run build:wasm` builds `fixi-wasm` and copies its artifact to
`dist/fixi_core.wasm` (keep the file name: consumers reference it).

## Library crate API (`fixi`)

Names are indicative; keep them idiomatic.

```rust
pub struct Document { /* owns the bytes: Arc<[u8]> */ }

impl Document {
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>, opts: &ParseOptions) -> Result<Self, Error>;
    pub fn format(&self) -> Format;                 // Fits | Xisf
    pub fn hdus(&self) -> &[Hdu];                   // logical HDUs (XISF channels included)
    pub fn read_image(&self, index: usize, opts: &ReadOptions) -> Result<Image, Error>;
    pub fn warnings(&self) -> &[Warning];           // parse-time warnings
}

pub struct ParseOptions { pub compliance: Compliance }   // Strict | Compat
pub struct ReadOptions  { /* empty for now; specs 3 and 7 add fields */ }

pub struct Hdu {
    pub index: usize,
    pub kind: HduKind,          // Image | CompressedImage (spec 1) | BinTable | AsciiTable | Other
    pub header: Header,
    pub extname: Option<String>,
    pub shape: Vec<usize>,      // NAXIS1.. order, empty when no data
    pub data_offset: usize,
    pub data_len: usize,
}

pub struct Image {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,         // spec 3 turns this into a typed enum
    pub min: f64, pub max: f64, // over finite values; NaN when none
    pub blank_count: usize, pub nan_count: usize,   // from spec 2
    pub header: Header,         // header of the image actually returned
    pub warnings: Vec<Warning>,
}

pub fn zscale(data: &[f32], width: usize, height: usize, opts: &ZscaleOptions) -> Result<ZscaleResult, Error>;
pub fn star_metrics(data: &[f32], width: usize, height: usize, opts: &StarMetricsOptions) -> Result<StarMetrics, Error>;
```

`Error` (use `thiserror` only if it builds cleanly for wasm32 with no
std issues; otherwise implement `Display` by hand):

```rust
pub enum Error {
    Truncated { hdu: usize, needed: usize, available: usize },
    InvalidKeyword { hdu: usize, key: String, reason: String },
    MissingKeyword { hdu: usize, key: String },
    Unsupported { hdu: Option<usize>, what: String },
    NotAnImage { hdu: usize },
    IndexOutOfRange { index: usize, count: usize },
    Decompression { hdu: Option<usize>, codec: String, reason: String },
    Checksum { image: usize, algorithm: String },
    InvalidArgument(String),
    Xisf(String),
}
pub struct Warning { pub code: &'static str, pub hdu: Option<usize>, pub message: String }
```

Rules:

- `#![forbid(unsafe_code)]`, `#![deny(missing_docs)]` on public items.
- No `serde` in the default features. Optional feature `serde` adds
  `Serialize` derives (used by `fixi-wasm`).
- Features: `xisf` (default on), `analysis` (zscale + photometry,
  default on). FITS core is always on.
- No `println!`, no panics on malformed input. Add a fuzz-style unit test
  that feeds truncated / random byte slices to `Document::from_bytes`
  and asserts `Err`, never panic (a simple loop with a seeded RNG is
  enough; `cargo fuzz` is optional).

## WASM binding ABI (`fixi-wasm`)

All functions return `i32`: `>= 0` success (a handle or 0), `< 0` an
error code. On error, the error is stored **in a buffer handle**
retrievable once, not in a global "last error".

Handle tables live in `thread_local!` (wasm32 is single-threaded) and
use generational or monotonically increasing IDs, never reused within a
session, so a stale handle yields an error instead of another object.

```
// memory
fixi_alloc(len) -> ptr                    // unchanged
fixi_dealloc(ptr, len)                    // unchanged
fixi_version_ptr / fixi_version_len       // unchanged

// documents
fixi_doc_open(ptr, len, flags, err_out: *mut u32) -> i32 doc_handle
    // takes ownership of the bytes at ptr (no extra copy): the TS side
    // allocates with fixi_alloc, writes the file, then hands it over.
    // flags bit0 = strict.
fixi_doc_close(doc) -> i32
fixi_doc_summary(doc) -> i32 buf_handle   // JSON summary (same shape as today + warnings)

// images
fixi_doc_read_image(doc, index, opts_ptr, opts_len, err_out) -> i32 img_handle
    // opts = small JSON object, empty for now (extended by specs 3/7)
fixi_img_meta(img) -> i32 buf_handle      // JSON meta, same shape as today's meta + spec-2 fields
fixi_img_data_ptr(img) -> *const f32
fixi_img_data_len(img) -> usize
fixi_img_free(img) -> i32

// analysis (input = f32 slice already in WASM memory, e.g. an img's data)
fixi_zscale(data_ptr, len, width, height, contrast, numsamples, perline, err_out) -> i32 buf_handle
fixi_star_metrics(data_ptr, len, width, height, …, err_out) -> i32 buf_handle

// buffers (JSON / error strings)
fixi_buf_ptr(buf) -> *const u8
fixi_buf_len(buf) -> usize
fixi_buf_free(buf) -> i32
```

Notes:

- `fixi_zscale` / `fixi_star_metrics` must accept a pointer into an
  existing image's data, so that the pixels of an image read in WASM are
  analysed **without a round trip** through JS (today the TS side
  re-serialises the Float32Array into bytes and the Rust side re-parses
  them with `parse_f32_le_values`).
- Serialisation with `serde_json`. The JSON **shapes must stay identical**
  to today's (same keys, same nesting) plus the additive fields. Write a
  Node test that snapshots the summary and meta JSON of every fixture
  **before** the refactor and compares after.
- Keep the old exports (`fixi_parse_summary`, `fixi_extract_image`,
  `fixi_last_*`, …) **only if** a consumer outside this repo calls them
  directly. Check JS9 integration code in `~/arcsecond/libs/js9` before
  deleting; if JS9 only goes through `dist/fixi.js`, delete them.

## TypeScript side

- `wasm-loader.ts`: replace `parseSummary` / `extractImage` with a
  `WasmDocument` wrapper (`open`, `summary`, `readImage`, `close`) and a
  `FinalizationRegistry` safety net that calls `fixi_doc_close` /
  `fixi_img_free` if the JS object is garbage-collected (still close
  explicitly in normal paths).
- `FixiCacheEntry` keeps the document handle so repeated `extractHDU`
  calls on the same source do not re-copy or re-parse.
- Copy image data out of WASM memory into a JS-owned `Float32Array`
  before freeing the image handle (memory can grow and detach views).
- Public `Fixi.*` signatures unchanged.

## Tests

- All existing Rust tests moved into the library crate and passing.
- All existing Node tests passing unchanged.
- JSON snapshot test (before/after) for every fixture in `test/data`.
- Handle tests: double close → error, use after close → error, 1 000
  open/read/close cycles on `M31.fits` → WASM memory (`memory.buffer
  .byteLength`) stops growing after the first cycles.
- `fixi-crosscheck`: for every fixture, open with `fixi` and with
  `fitsio`; compare HDU count, kinds, shapes, `BITPIX`, and pixel values
  of every image HDU (exact equality for integer data after scaling,
  equal as f32 for float data). Add a CI job (Ubuntu, `apt-get install
  libcfitsio-dev`) running `cargo test -p fixi-crosscheck`. The publish
  workflow does not run it.
- `cargo build -p fixi --target wasm32-unknown-unknown --no-default-features`
  compiles (proves the FITS core alone is wasm-clean).

## Out of scope

- Changing the pixel type (spec 3), partial reads (spec 7), tables in
  Rust (spec 5). Leave `ReadOptions` empty but present.
- Multithreading in WASM.

## Acceptance criteria

- `grep -rn "unsafe" rust/fixi/` returns nothing.
- No `static … Mutex` in either crate.
- Opening a file then reading N HDUs copies the file into WASM memory
  exactly once (assert with a counter in a test build, or by measuring
  `memory.buffer.byteLength`).
- Package version bumped, `CHANGELOG.md` updated, README "Layout"
  section updated.
