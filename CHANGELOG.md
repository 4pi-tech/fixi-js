# Changelog

## 0.26.0

Rows of a table filtered and sorted (spec 14): `Fixi.selectRows(source,
hdu, {filter, sort, descending})` and `doc.selectRows` give the row
numbers that pass a filter (the binning filter's language), in the order
of a column (stable, NaN and blanks last). For table views that read
rows as they scroll.

## 0.25.0

Every projection JS9 and DS9 read, their distortions, and `.Z` files
(spec 13).

- All the projections of FITS WCS paper II and HEALPix, as WCSLIB: AZP,
  SZP, TAN, STG, SIN (generalised), NCP, ARC, ZPN, ZEA, AIR, CYP, CEA, CAR,
  MER, SFL / GLS, PAR, MOL, AIT, COP, COE, COD, COO, BON, PCO, TSC, CSC,
  QSC, HPX, XPH, with their PV parameters and WCSLIB's bounds; a moved
  reference point (`PVj_1`, `PVj_2`), `PVj_3` / `PVj_4`. Checked against
  WCSLIB's own routines point by point (`test/wcs-projections.test.js`).
- Distortions: SIP with any projection, TPV, IRAF's TNX and ZPX (WAT
  cards).
- Latitudes near the reference point of a zenithal projection are exact
  (atan2 instead of asin: ~1e-8° before).
- `Fixi.wcs.celestial(header)`: the celestial WCS as numbers, for callers
  outside JS9; `Fixi.wcs.projections`.
- Unix `compress` (`.Z`, magic `1F 9D`) is read like gzip and bzip2;
  `Fixi.open` refuses it (no partial reads).

## 0.24.1

`Fixi.init` works in a Web Worker. Without a `document` the loader took the
runtime for Node and read `fixi_core.wasm` with `require("fs")`, failing with
"Node require() is not available". The core now comes from disk only in Node
itself (`process.versions.node`, no DOM); everywhere else it is fetched from
`baseURL` (`test/worker.test.js`).

## 0.24.0

Exact celestial WCS in the JS9 adapter (spec 12). wcs-lite was linear (no
projection, no cos δ, no distortion): right at the reference pixel only,
arcminutes off at the edge of a wide field, meaningless near a pole.

- Projections TAN, SIN, ARC, STG, ZEA, CAR, CEA, MER, SFL, AIT (FITS WCS
  paper II), with SIP distortion (`AP`/`BP` when given, else iteration),
  `PC` matrices, `LONPOLE` / `LATPOLE`, swapped axes. Matches astropy
  (WCSLIB) to 0.01″ (`test/wcs.test.js`).
- Headers it cannot do exactly get no WCS (`initwcs` returns 0): other
  projections, other distortions (`TPV`, `ZPX`, `-TAB`), generalised SIN,
  `PV1_n`, a celestial axis without its pair, no `CD` nor `CDELT`.
- Systems: the native one from the header (galactic and ecliptic axes were
  labelled FK5; no `RADESYS` nor `EQUINOX` is now ICRS, was FK5).
  `wcssys` converts between ICRS, FK5 (any equinox), galactic and ecliptic
  instead of relabelling; FK4 is kept as it is (switching it is refused).
- Off the projection, `pix2wcs` / `wcs2pix` return an empty string.
- `wcsinfo` adds `equinox`.

## 0.23.0

Editing XISF headers (spec 11, phase 3): the FITS keywords of an image.

- `editable_cards` / `edit_header` on an XISF document work on the image
  holding the logical HDU (all its channels): its `<FITSKeyword>` elements,
  in order, the structural FITS keywords (and checksums) kept and locked.
- The XML is edited in place: only the image's keyword elements change;
  properties, other images, colour filter arrays and whitespace stay as
  written, untouched keywords keep their exact text, and an unchanged edit
  gives back the same file (checked on the PixInsight fixture and a 184 MB
  PixInsight RGB file). New values are written in FITS form (strings
  quoted, `''` escaped), attributes XML-escaped; an image without keywords
  gets them (a self-closing `<Image/>` is opened).
- Data blocks are never read. When the new XML fits before the first
  block, nothing moves (the usual case: the file keeps its length); else
  every attachment moves by whole steps of the file's
  `XISF:BlockAlignmentSize` (4096 by default) and every
  `location="attachment:…"` is rewritten (warning `xisf_blocks_moved`).
- Fix: XISF keyword string values had their `''` escapes kept (`O''Brien`);
  they are unescaped as in FITS headers.

## 0.22.0

Editing the header of a tile-compressed image (spec 11, phase 2).

- The image's own keywords sit verbatim in the compressed table's header:
  `editable_cards` / `edit_header` on a compressed HDU edit them there, with
  the same rules as phase 1 (byte-identical untouched cards and files,
  locked cards in place, checksums kept valid). The tiles and the heap are
  never read: the new file is the new table header and ranges of the old.
- Locked besides the structural keywords: the compression keywords
  (`ZIMAGE`, `ZCMPTYPE`, `ZBITPIX`, `ZNAXIS`/`ZNAXISn`, `ZTILEn`,
  `ZNAMEn`/`ZVALn`, `ZQUANTIZ`, `ZDITHER0`, `ZSIMPLE`, `ZTENSION`, `ZEXTEND`,
  `ZPCOUNT`, `ZGCOUNT`, `ZBLANK`, `ZSCALE`, `ZZERO`, …) and the table's
  column description (`TTYPEn`, `TUNITn`, `TDISPn`).
  `is_compression_keyword()`. An ordinary keyword starting with Z
  (`ZEROPT`) stays editable.
- `ZHECKSUM` (the uncompressed image's header checksum) is kept while
  nothing changes and removed after an edit, with a `zhecksum_dropped`
  warning: it cannot be recomputed without decompressing. `ZDATASUM` stays
  valid (the pixels do not change).
- Tests: every `.fz` fixture comes back identical when nothing changes; an
  edited compressed image keeps its pixels (byte for byte), its compression
  keywords and a valid table checksum; compression keywords refused;
  ZHECKSUM kept / dropped; Node test on a fixture.

## 0.21.0

Editing headers in place (spec 11, phase 1: uncompressed FITS, images and
tables).

- `Document::editable_cards(index)`: the cards a user may edit, each with
  its position and original line(s). Left out: the locked cards, what the
  data's layout and meaning depend on (`SIMPLE`, `XTENSION`, `BITPIX`,
  `NAXIS`/`NAXISn`, `EXTEND`, `PCOUNT`, `GCOUNT`, `GROUPS`, `BZERO`,
  `BSCALE`, `BLANK`, `TFIELDS`, `THEAP`, `TFORMn`, `TBCOLn`, `TSCALn`,
  `TZEROn`, `TNULLn`, `TDIMn`), and `CHECKSUM` / `DATASUM`.
- `Document::edit_header(index, cards, options)`: the full, ordered list of
  editable cards wanted in, the file out as `Part`s, the new header bytes
  and byte ranges of the original, so the data is never read nor copied.
  - Unchanged cards keep their line(s) byte for byte. Nothing changed gives
    the same file: checked on every FITS fixture.
  - Locked cards keep their places, a locked card further down staying
    next to the editable card it followed.
  - New cards in fixed format, `HIERARCH` and `CONTINUE` as needed; long
    commentary split over cards (warning `commentary_split`).
  - Locked / managed keywords, invalid keywords, non-finite or non-ASCII
    values refused, naming the HDU and the keyword.
  - A header growing or shrinking across a block boundary moves what
    follows by whole blocks.
  - Checksums: `Keep` (default) writes the checksum cards the HDU had, in
    their places, recomputed from `DATASUM` (the data is summed only for a
    `CHECKSUM` without `DATASUM`); `Always`, `Remove`. A checksum already
    wrong before the edit is reported (`checksum_was_invalid`).
  - In-memory and lazy documents alike. Tile-compressed images and XISF:
    `Error::Unsupported` (phases 2 and 3).
- WASM: `fixi_doc_editable_cards`, `fixi_doc_edit_header` (a blob: the
  parts in its metadata, the header in its data).
- TypeScript: `Fixi.open(source).editableCards(hdu)`,
  `.editHeader(hdu, cards, { checksum })` and `Fixi.editedBlob(original,
  edit)`: a `Blob` of the new header and slices of the original (a 50 MB
  frame is edited with under 10 MB allocated).

## 0.20.0

RGB XISF images as one colour image. An XISF image with `colorSpace="RGB"`
(or `RGBA`) is still listed as one logical HDU per channel; with
`ReadOptions::combine_rgb` / `{ combineRgb: true }`, reading any of its
channels returns the whole image: `shape [w, h, 3]`, R, G, B planes in turn
(alpha left out), `color: "rgb"`, header `NAXIS3 = 3`, `CTYPE3 = 'RGB'`,
`FIXI_COLORSPACE = 'RGB'` (`FIXI_CHANNEL` and `EXTNAME` removed). Planar and
interleaved storage, every sample format, regions, strides and every output
type (native included) work as for one channel. Other images ignore the
option.

- `Image::is_rgb()`; the `color: "rgb"` metadata now covers both kinds of
  colour image (debayered frames and combined RGB XISF).
- JS9 adapter: on by default (`globalOpts.combineRgb`, or per load);
  `combineRgb: false` keeps one HDU per channel.
- Tests: planar, interleaved, native output, RGBA, regions, non-RGB colour
  spaces, the ABI option, and `test/rgb-xisf.test.js` through
  `Fixi.readImage` and the JS9 adapter.

## 0.19.0

Raw colour frames (spec 10): the colour filter array of a one-shot-colour
camera's mosaic is detected, and the frame can be debayered into R, G and B
planes.

- Detection: FITS `BAYERPAT`, `XBAYROFF`, `YBAYROFF` (and `ROWORDER`,
  reported only), the XISF `ColorFilterArray` element (a `BAYERPAT`
  FITSKeyword otherwise). `Image::cfa` / the `cfa` field of `readImage`
  (pattern as written, effective pattern, offsets, row order, source), on
  every read. The pattern names the cell at the first stored pixel; fixi
  never reorders rows, so `ROWORDER` does not change it (checked on a ZWO
  ASIAIR frame of M27). Non-Bayer arrays (X-Trans, CYGM) and `BAYERPAT` on
  cubes or multi-channel XISF are warnings (`cfa-unsupported`,
  `cfa-ignored`), never errors.
- `ReadOptions::debayer` / `{ debayer: "bilinear" | "superpixel" }`: one
  image, `shape [w, h, 3]` (bilinear: missing colours are means of the
  nearest pixels of that colour, NaN neighbours skipped) or
  `[w/2, h/2, 3]` (superpixel: one RGB pixel per 2 x 2 cell, WCS rescaled).
  Header: `NAXIS3 = 3`, `CTYPE3 = 'RGB'`, `FIXI_CFA`, `FIXI_DEBAYER`,
  `FIXI_COLORSPACE`; `BAYERPAT` and offsets removed; the raw `cards` stay
  those of the file. Frames without CFA are read as usual. With a region,
  the pattern stays aligned (superpixel rounds the box out to whole cells).
  Not with `native` output, a stride or a thumbnail.
- `cfaPattern` overrides the file's pattern.
- JS9 adapter: frames are debayered by default (`debayer: "bilinear"`), set
  through `configureForJS9`'s `globalOpts.debayer` or per load; a
  debayered frame is an HDU with `naxis: 3`, `axis: [0, w, h, 3]`,
  `color: "rgb"` and `cfa`. JS9 needs the matching release to show it in
  colour.
- 4144 x 2822 frame in Node (release WASM): raw read 70 ms, superpixel
  50 ms, bilinear 160 ms.
- Internals: the region / stride WCS rewrite generalised to fractional
  starts (`update_wcs`).
- Tests: patterns, offsets, both algorithms on synthetic mosaics (constant
  and linear planes exact, NaN neighbours, odd sizes), regions, WCS,
  overrides, XISF element and keyword, refusals, the ABI, and
  `test/bayer.test.js` on a generated fixture through `Fixi.readImage` and
  the JS9 adapter.

## 0.18.0

Lazy sources (spec 7, part 2): a file can be opened without being loaded
whole, from a browser `Blob` / `File`, a Node file handle or any
random-access reader.

- `ByteSource` (`len`, `read_at`, and a `prepare(ranges)` hint), for
  in-memory bytes, native files (`FileSource`) and `Prefetched` (below).
  `Document::open(source)` reads the headers block by block and skips the
  data units by offset arithmetic. Then each read fetches only what it
  needs: the selected rows of an uncompressed image (a 64 x 64 box of the
  2.1 MB M57 crop reads its 64 rows, 6 % of the file), the data unit of a
  tile-compressed image (not the rest of the file), the data unit of a
  table (kept once read). Headers need no read at all.
- Not lazy: XISF (the header is an XML document; the file is read whole)
  and gzip / bzip2-compressed files (no random access: inflate first).
- WASM: asynchronous pre-fetch, as the spec suggests, since the main thread
  has no synchronous `Blob` reads. Rust never calls into JavaScript: a call
  that needs bytes not supplied yet fails with the code `"source"`, having
  recorded every range the call needs (`prepare` announces them all), and
  JavaScript fetches them, supplies them and calls again. Opening takes
  about one round per HDU header (64 KB fetched at a time); a read takes
  one or two. `fixi_source_new` / `_supply` / `_missing` / `_clear` /
  `_free`, `fixi_doc_open_source`; every document export works on a lazy
  document.
- TypeScript: `Fixi.open(source)` returns a document with `hdus`,
  `readImage`, `getHeader`, `readTable`, `readColumn`, `close`, giving
  exactly what the whole-file functions give. The JS9 path is unchanged.
- API changes: `Document::bytes()` returns `Option<&[u8]>` (`None` for a
  lazy document); `Document::verify_checksums()` returns a `Result` (a
  lazy document reads the file for it, in 4 MB chunks); `Error::Source`.
- Tests: every fixture read through a file source and through the
  pre-fetch protocol equals the in-memory read (images in every output
  type, regions, strides, thumbnails, headers, tables, checksums); bytes
  read are counted (opening, a region, a compressed HDU, a table read
  once); the protocol needs at most one round per HDU to open and two per
  read; source errors and truncated files are reported as before.

## 0.17.1

- Fix: a JS9 adapter error in `handleFITSFile` / `getFITSImage` (a bad
  filter, an unreadable file, a handler that throws) was passed to
  `options.error` and then thrown again inside the promise's `catch`,
  leaving an unhandled rejection that ends a Node >= 15 process (and logs
  an "Uncaught (in promise)" error in browsers). Asynchronous errors now go
  to `options.error` only, or to `console.error` when there is no such
  callback (also when the callback itself throws). `getFITSImage` without
  a resolvable source still throws synchronously, and now stops there.
  Present since fixi 0.1.
- Tests: `test/adapter-errors.test.js` fails on any unhandled rejection;
  the test files no longer silence them.

## 0.17.0

Writing FITS (spec 8).

- `FitsWriter`: a primary HDU (`add_empty_primary`, or the first
  `add_image`) followed by any number of `IMAGE` extensions, then
  `finish()` gives the file's bytes. `WriteImageOptions`: `bitpix`,
  `scaling` (`BZERO`, `BSCALE`), `blank`, `checksum` (default on), `shape`
  (default: the header's `NAXISn`, else one axis).
- The writer sets `SIMPLE` / `XTENSION`, `BITPIX`, `NAXIS`, `NAXISn`,
  `EXTEND`, `PCOUNT`, `GCOUNT` in the mandatory order, and `BZERO`,
  `BSCALE`, `BLANK`, `CHECKSUM`, `DATASUM`; copies in the given header are
  dropped (`structural_keyword_replaced` warning when `BITPIX` or the axes
  disagree with the data). Every other card is written as it was read, in
  order; new cards are formatted per spec 4 (fixed format, `HIERARCH`,
  `CONTINUE` with `LONGSTRN` added). Characters outside printable ASCII
  become `?` (`non_ascii_replaced` warning).
- Encodings: each pixel type has its own `BITPIX`, unsigned types with the
  standard `BZERO` (`U64`: `BZERO = 9223372036854775808`, exact). Floats
  written to an integer `BITPIX` are rounded half away from zero after
  `BZERO` / `BSCALE`, as cfitsio; NaN needs `blank`, and values out of range
  are an error. Integer data written with their own `BITPIX` are stored
  values: `scaling` and `blank` are declared, so a native read is written
  back unchanged. NaN in float data stays IEEE NaN.
- `CHECKSUM` / `DATASUM` per the FITS checksum convention (cfitsio's
  encoding). On read, `Document::verify_checksums()` (or
  `ParseOptions::verify_checksums`) reports `checksum_mismatch` /
  `datasum_mismatch` warnings. Two fixtures have a stale `CHECKSUM`
  (`arc001.fts`, and the hand-patched `int16.hcomp.s4.smooth.fits.fz`);
  fitsverify agrees.
- `Header::parse(lines)` builds a header from card lines.
- WASM: `fixi_writer_new` / `_add` / `_finish` / `_free`. TypeScript:
  `Fixi.writeFITS([{ header, data, shape, bitpix, scaling, blank,
  checksum }])` returns a `Uint8Array`. `header` can be cards (the
  `Fixi.getHeader` shape), card lines or a flat object; a `Fixi.readImage`
  result can be passed as it is (its cards, with its current values on
  top, so a region read keeps its sub-image WCS).
- JSON numbers are now parsed exactly in WASM (serde_json
  `float_roundtrip`); before, a value could come back 1 ulp off.
- Tests: every image fixture (FITS, compressed, XISF) written and read
  back with bit-identical pixels and the same keywords in the same order;
  every native type, 1 x 1, empty primary with 3 extensions, `U16`, `U64`,
  NaN with and without `BLANK`, a 200-character string, `HIERARCH`.
  cfitsio reads the 36 written files with identical keywords and pixels and
  validates their checksums; fitsverify finds nothing in them that it does
  not find in their source files (34 of 36 fully clean).
- Not done: tile-compressed output, tables (out of scope for spec 8).

## 0.16.0

Ordered header model, `CONTINUE`, `HIERARCH` (spec 4).

- `Header` keeps every card in file order (`Header::cards` / `iter`):
  keyword, kind (value, commentary, `HIERARCH`, `END`), value, comment and
  the 80-character line(s) it came from. `get` (first occurrence, as
  cfitsio, case-insensitive), `get_all`, `get_i64` / `get_f64` / `get_str` /
  `get_bool`, `history()`, `comments()`. `Document::header(index)` gives an
  HDU's header (for a tile-compressed image, the image header it holds).
- Parsing follows FITS 4.0 §4: the comment starts at the first `/` outside
  the quotes; `''` inside strings; `D` exponents; values beyond `i64` kept
  exactly (`Value::BigInt`, e.g. `BZERO = 9223372036854775808`); complex
  values (`Value::Complex`); `KEY =` alone is `Value::Undefined`.
- `CONTINUE` long strings are joined (the card keeps all its lines and the
  last comment). `HIERARCH` cards are read: `HIERARCH ESO DET CHIP NAME =
  'CCD-44'` is the keyword `ESO DET CHIP NAME`.
- A value keyword repeated in a header: the first value wins (it was the
  last) and a `duplicate_keyword` warning is emitted. Invalid keyword
  characters and non-ASCII bytes are errors in strict mode, warnings in
  compat mode (non-ASCII bytes become `?`). A stray `CONTINUE` is a
  commentary card with an `orphan_continue` warning.
- `Header::to_blocks()` renders the cards as header blocks; for every
  fixture it reproduces the file's header bytes exactly (prepares FITS
  writing, spec 8). `Card::new` formats a value card (fixed format,
  `HIERARCH` for long keywords, `CONTINUE` for long strings);
  `insert` / `remove` keep the cards and the keyword map in step.
- JS9 path: the `header` object keeps its shape. New: `HIERARCH` keys under
  their name (`"ESO DET CHIP NAME"`), joined `CONTINUE` strings instead of
  the first piece, complex values as `[re, im]`. `card` / `cards` are the
  file's lines, unchanged.
- WASM: `fixi_doc_header` (JSON). TypeScript: `Fixi.getHeader(source, hdu)`
  returns `[{ keyword, kind, value, valueType, comment }]` (a big integer as
  its exact text, complex as `[re, im]`).
- API changes for Rust users: `Header::cards()` now returns the parsed
  cards (the file's lines are `raw_cards()`), `Header::iter()` iterates
  cards (the keyword map is `values()`), `Value` has three new variants.
- Fix: a `BITPIX = 64` image under the unsigned convention (`BZERO =
  2^63`) read as `f32` / `f64` added `BZERO` in floating point after
  rounding the stored value, so small values were wrong (stored
  `-2^63 + 1` gave 0, not 1). The sum is now exact, then rounded once,
  as in cfitsio. Found by the new fixture's cfitsio cross-check.
- Tests: every rule on synthetic cards; a new fixture
  (`fits/header-conventions.fits`: `CONTINUE` over three cards, complex,
  undefined, `BZERO` 2^63 on a 64-bit image, `HIERARCH` with and without
  blanks around `=`) and the ESO header of `fits/arc001.fts`; byte-for-byte
  header round trip on every fixture; cfitsio reads the same value and
  comment for all 1592 keywords of the fixtures (154 `HIERARCH`, `CONTINUE`
  included); mutated headers never panic. The JSON snapshot test now
  allows the new `HIERARCH` keys, and nothing else.

## 0.15.0

Binary and ASCII tables in Rust (spec 5). The TypeScript table parser and
its `new Function` filter compiler are gone; `src/fits-table.ts` is down to
59 lines that call the WASM.

- `Document::read_table(index)` gives a `Table`: kind (binary / ASCII),
  rows, columns (`TFORM`, `TDIM`, `TUNIT`, `TSCAL` / `TZERO`, `TNULL`,
  `TLMIN` / `TLMAX`, offsets, widths) and `column(ref, rows, options)`
  returning typed data: L, X (bits), B, signed byte (`TZERO = -128`), I, J,
  K, unsigned I / J / K (`TZERO` 2^15 / 2^31 / 2^63, the last one checked
  on the card text), E, D, C, M, A, and P / Q variable-length arrays.
  Scaling and `TNULL` (to NaN) are applied unless asked not to. ASCII
  tables (`TABLE`): `Aw`, `Iw`, `Fw.d`, `Ew.d`, `Dw.d`, implied decimals,
  blank and `TNULL` fields.
- Event binning (`bin_events`) ported line by line from the TypeScript:
  same column picking, ranges, centring, WCS copy (`TCRVL` / `TCDLT` /
  `TCRPX` / `TCTYP` / `TCUNI` / `TCROT` and the `TC*n` forms) and card
  formatting, so JS9 gets identical images and headers.
- Filters are parsed and evaluated by a small Rust expression language with
  the JavaScript semantics the old compiled filters had: `+ - * / %`,
  comparisons, `&& || !`, `Math.*` / bare `abs sqrt log exp pow min max
  floor ceil round sin cos tan atan2 ...`, column names, `col=lo:hi` ranges
  (either end open). No `eval`, no `new Function`: a hostile filter is a
  parse error. Limits: 16 KB, 64 levels of nesting, 2000 nodes.
- Behaviour changes: a single `=` outside a range now means equality (it was
  an assignment that made the filter always true); X columns get their real
  byte width in the table metadata (it was `repeat` bytes).
- WASM: `fixi_doc_read_table` (JSON), `fixi_doc_read_column` and
  `fixi_doc_bin_table` (blob handles: JSON metadata plus a binary payload,
  `fixi_blob_*`). TypeScript: `Fixi.readTable(source, hdu)`,
  `Fixi.readColumn(source, hdu, column, { start, end, scaling })` (a typed
  array per column type; complex columns as interleaved pairs).
- Tests: a golden snapshot of the old TypeScript binning (47 cases: 36
  filters, option sets, synthetic tables), identical; every column of three
  new fixtures (`test/data/tables/`) against cfitsio, identical (ASCII
  numbers within 1 ulp, where cfitsio's own parsing rounds off); hostile
  filters; mutated tables never panic.
- Not done: ASCII tables can be read but the JS9 path still bins binary
  tables only, as before.

## 0.14.0

Partial reads (spec 7, part 1): a box, cube planes, rows, decimation,
thumbnails, without decoding the rest of the HDU.

- `ReadOptions::region` (`Region::new(start, end)`, `Region::plane(k)`,
  `Region::rows(y0, y1)`; 0-based, end exclusive, FITS axis order) and
  `ReadOptions::stride` (nearest-sample decimation per axis);
  `Document::read_thumbnail(index, max_side)` (and `read_thumbnail_as` for
  another output type). Bounds are validated; an empty region is an error.
- Uncompressed images copy out only the selected samples' bytes, then
  decode them exactly like a whole image (every output type, BLANK,
  scaling). Tile-compressed images decompress only the tiles that intersect
  the selection. XISF selects from the decoded block (a compressed XISF
  block must still be inflated whole). `min` / `max` / NaN and BLANK counts
  cover the returned pixels only.
- The returned header describes the sub-image: `NAXISn`, `CRPIXn` shifted
  and divided by the stride, `CDi_j` columns (or `CDELTn`, added when only a
  `PC` matrix is present) scaled by it, WCS alternates included, and IRAF's
  `LTVn` / `LTMn_n` composed with any existing values.
- WASM: `fixi_doc_read_image` options take `region` (`null` ends: "to the
  end"), `stride` and `thumbnail`. TypeScript: `Fixi.readImage(source, hdu,
  { region, stride, thumbnail, output })`.
- Full reads are unchanged (bit for bit, and in speed: 82 MB RICE int16 in
  ~300 ms, as before).
- Tests: every image fixture and compression codec, in every output type,
  against an independent slice of the full read; cube planes; a tile
  counter (a 64 x 64 box of a 25-tile image decompresses 4 tiles);
  thumbnails; XISF planar and interleaved; the sub-image WCS (to 1e-9 deg,
  and through wcs-lite); cfitsio `fits_read_subset` gives identical values
  on 64 region reads. New fixtures: `fits/cube-5.fits` and
  `compressed/tiles/cube.rice.fits.fz`.
- Not done: part 2 of the spec (lazy byte sources, so a file need not be
  loaded whole into WASM memory), an optional separate PR.

## 0.13.0

Native pixel types and f64 output (spec 3). The JS9 path is unchanged.

- `ReadOptions::output`: `OutputType::F32` (default, as before), `F64`
  (physical values in double precision, `BLANK` -> NaN), `Native` (stored
  values, unscaled, `BLANK` left in place, in the stored type). Native
  applies the unsigned conventions exactly: `BZERO` -128 / 2^15 / 2^31 /
  2^63 with `BSCALE` 1 give `I8` / `U16` / `U32` / `U64`; BZERO = 2^63 is
  recognised from the card text, since 2^63 - 1 parses to the same f64.
  Otherwise `Image::scaling` says what is left to apply (with `BLANK` as a
  value of the returned type). XISF native output is the sample format.
  Tile-compressed images support all three (native on integer images).
- `Image::data` is now a typed `PixelData` (`dtype()`, `as_f32()`,
  `as_f64()`, `to_f64_vec()`); `Image::output` records the choice. F64
  headers have `BITPIX = -64` and no `BZERO` / `BSCALE` / `BLANK`; the F32
  header is unchanged (JS9 never re-applies `BZERO` / `BSCALE`, and reads
  `BLANK` only for integer data, so there was no bug to fix there).
- `zscale_f64` and `star_metrics_f64`. Star metrics subtract a reference
  level in f64 before running the f32 detector, so a large background keeps
  its precision; same speed as the f32 path (179 vs 178 ms on 1024x1024).
- WASM: `fixi_doc_read_image` options take `{"output": "f32" | "f64" |
  "native"}`; image metadata gains `dtype` (and `scaling` for native);
  `fixi_img_data_ptr` is a byte pointer, `fixi_img_data_bytes` its length,
  `fixi_img_dtype` the pixel type as a code (cheaper than the metadata);
  `fixi_zscale_f64`, `fixi_star_metrics_f64`.
- TypeScript: `Fixi.readImage(source, hdu?, { output })` returns the matching
  typed array (`BigInt64Array` / `BigUint64Array` for 64-bit integers).
  `computeZscale` / `computeStarMetrics` keep `Float64Array` input in f64.
- Tests: every BITPIX x output type with extremes (`i32::MAX`, `i64::MAX`,
  2^24 + 1, 2^53 + 1, subnormals), the four unsigned conventions, BLANK in
  native output, f64 property test; cfitsio cross-check now also compares
  f64 output bit for bit and native output plus scaling on 29 / 13 image
  HDUs; `test/precision.test.js` through the public API.

## 0.12.0

Faster pixel decoding (spec 9). Output unchanged, bit for bit.

- New `pixels` module: one loop per sample type, dispatched once, writing
  into a pre-sized output with min / max / NaN count in the same pass.
  Integer data with an integral `BZERO` and `BSCALE = 1` is decoded in
  integers (exact). Used by FITS images and by XISF samples.
- 4096 x 4096 in Node (WASM): BITPIX 16 with BZERO 32768 28.2 -> 10.5 ms,
  BITPIX 32 34.0 -> 13.0 ms, BITPIX -32 26.8 -> 14.2 ms; natively every
  case is 1.8-9x faster. Full table in `test/bench/RESULTS.md`.
- **The WASM core is now built with WebAssembly SIMD** (`npm run
  build:wasm`): BITPIX 16 decodes in 3.0 ms (9.4x), BITPIX 32 in 10.0 ms.
  It needs Chrome 91+, Firefox 89+, Safari 16.4+ (iOS 16.4+) or Node
  16.4+; older runtimes get an explicit error. `npm run build:wasm:scalar`
  builds the same source without SIMD.
- Benchmarks: `npm run bench` (WASM, `test/bench/decode.bench.js`) and
  `cargo bench -p fixi` (native, criterion).
- Property test: random buffers for every BITPIX with random BZERO / BSCALE
  / BLANK decode exactly as the previous per-pixel decoder (kept in the
  tests as the reference).

## 0.11.0

Tile-compressed FITS images, phase B (spec 1): every codec of the
standard is now decoded.

- `HCOMPRESS_1`, translated from cfitsio's `fits_hdecompress.c`: quadtree
  bit planes, Huffman codes, inverse H-transform, lossy streams
  (`scale > 1`) and smoothing (`SMOOTH = 1`, which spec 1 allowed to leave
  unsupported). 8/16-bit images follow cfitsio's 32-bit path, others its
  64-bit one, quantized floats included.
- `PLIO_1`, translated from cfitsio's `pl_l2pi` (IRAF pixel lists).
- New fixtures: lossy HCOMPRESS (`-s 4`), the same with `SMOOTH = 1`, and
  HCOMPRESS on quantized floats. The cfitsio cross-check now covers 29 image
  HDUs, all bit-identical; the Node test checks the lossless codecs against
  the originals and lossy HCOMPRESS against the noise level.

## 0.10.0

Tile-compressed FITS images, phase A (spec 1).

- `BINTABLE` HDUs with `ZIMAGE = T` (fpack, `*.fits.fz`) are images:
  `HduKind::CompressedImage`, summary `kind: "compressed-image"` with
  `ZBITPIX` / `ZNAXISn` as `bitpix` / `axes` and a new `compression`
  entry `{ type, tile, quantize }`. `read_image` / `extractHDU` decode them;
  the JS9 adapter selects them by default and never bins them as a table.
- Codecs: `RICE_1` (translated from cfitsio, see README "Third-party code"),
  `GZIP_1`, `GZIP_2`, `NOCOMPRESS`; `GZIP_COMPRESSED_DATA` and
  `UNCOMPRESSED_DATA` fallback tiles; any tile shape, edge tiles included.
- Quantized floats: `NO_DITHER`, `SUBTRACTIVE_DITHER_1`,
  `SUBTRACTIVE_DITHER_2` (exact zeros coded -2147483646, as in cfitsio and
  the standard; spec 1 had -2147483647, which is the null value), `ZBLANK`
  nulls (column or keyword), per-tile `ZSCALE` / `ZZERO`. Unquantizing uses
  a fused multiply-add: when fpack shifts `ZZERO` to ~1e10 (images with
  nulls) the result otherwise depends on rounding twice.
- The image header is reconstructed as cfitsio presents it (`ZBITPIX` ->
  `BITPIX`, ..., compression and table keywords removed); the table header
  is kept as `compressedHeader` in the image metadata. `BZERO` / `BSCALE` /
  `BLANK` apply after decompression.
- New `fits/heap.rs`: binary-table layout and bounds-checked `P` / `Q`
  variable-length array descriptors (reused by spec 5).
- `HCOMPRESS_1` and `PLIO_1` HDUs are listed but `read_image` returns
  `Error::Unsupported` (phase B).
- Tests: Rice / dithering / heap / unshuffle unit tests; 15 fpack fixtures
  (`test/data/scripts/make-fpack-fixtures.sh`); cfitsio cross-check now
  covers them (24 image HDUs bit-identical); fuzz-style mutation of the
  compressed fixtures; `test/compressed.test.js` through the public API.
- Decode time in Node (Apple M-series): 82 MB int16 `RICE_1` in ~300 ms;
  84 MB quantized float32 (`SUBTRACTIVE_DITHER_2`, nulls) in ~350 ms.

## 0.9.0

Pure Rust library crate and a thin, handle-based WASM binding (spec 6).
The public `Fixi.*` API is unchanged.

- `rust/fixi-core` is split into a Cargo workspace:
  - `fixi`: the library. `Document` (parse once, read many), `Hdu`,
    `Header`, `Image`, `zscale`, `star_metrics`; typed `Error` naming the HDU
    and keyword; `Warning { code, hdu, message }`. `#![forbid(unsafe_code)]`,
    no global state, no JSON. Features `xisf`, `analysis`, `serde`; the FITS
    core alone builds for `wasm32-unknown-unknown` with no default features.
  - `fixi-wasm`: the binding, still shipped as `dist/fixi_core.wasm`. All
    `unsafe` and all JSON (`serde_json`) live here.
  - `fixi-crosscheck`: native comparison with cfitsio via `fitsio` (HDU
    kinds, shapes, `BITPIX`, every pixel, NaN masks). Run with
    `npm run test:crosscheck`; a CI job runs it on Ubuntu.
- New WASM ABI with handles instead of "last result" globals:
  `fixi_doc_open` takes ownership of the bytes (no extra copy),
  `fixi_doc_summary`, `fixi_doc_read_image`, `fixi_img_meta` /
  `fixi_img_data_ptr` / `fixi_img_data_len` / `fixi_img_free`,
  `fixi_zscale`, `fixi_star_metrics` (on an image's pixels in place, no round
  trip through JS), `fixi_buf_*`. Errors come back as `{code, message}` in a
  buffer handle. Handles are never reused. The old exports
  (`fixi_parse_summary`, `fixi_extract_image`, `fixi_compute_*`,
  `fixi_last_*`) are removed; nothing outside this package called them.
- The TypeScript side keeps one WASM document per source and compliance
  mode: a file is copied into WASM memory once, however many HDUs are read.
  A `FinalizationRegistry` frees documents and images that are dropped
  without being closed.
- JSON shapes are unchanged, checked against snapshots recorded from 0.8.0
  (`test/data/snapshots/json-v1.json`). Additive: `warnings` in the summary
  and `hdu` in each warning. Error messages are reworded and now carry a
  `code` property.
- Malformed FITS cards with invalid UTF-8 no longer risk a panic (keyword and
  value areas are decoded separately); zstd / zlib blocks cannot inflate past
  their declared size. A seeded fuzz-style test feeds truncated, bit-flipped
  and random input to the parser.

## 0.8.0

FITS `BLANK` is honoured and NaN is handled consistently (spec 2).

- Integer FITS pixels (`BITPIX` 8, 16, 32, 64) equal to `BLANK` decode to
  `NaN`. The comparison is made on the raw stored integer, before `BZERO` and
  `BSCALE`, so the unsigned 16-bit convention works as expected.
- Image results (and the JS9 HDU objects built from them) gain `blankCount`,
  `nanCount` and `warnings: { code, message }[]`. XISF results carry the same
  fields; XISF never applies a `BLANK` keyword.
- `dmin` / `dmax` are computed over finite pixels only. When an image has no
  finite pixel they are `NaN` (serialised as `null` by the WASM core, which
  never emits a bare `NaN` or `inf` in JSON).
- Unusable `BLANK` values: on a float image, ignored with warning
  `blank_on_float_image`; out of the `BITPIX` range, ignored with warning
  `blank_out_of_range`; not an integer, an error in strict mode and warning
  `invalid_blank` in compat mode.
- Star metrics: a candidate with a NaN pixel inside its aperture is rejected
  rather than measured, and counted in the new `rejectedNaN` field. Images
  with fewer than 16 finite pixels return an empty result with warning
  `too_few_finite_pixels` instead of running the detector. Results gain a
  `warnings` array.
- New fixture `test/data/fits/blank-i16.fits` and `test/blank.test.js`.
