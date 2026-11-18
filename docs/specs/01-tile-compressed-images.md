# Spec 1 — Read tile-compressed FITS images

## Context

Many archives and pipelines distribute images compressed with the FITS
**tiled image compression convention** (files produced by `fpack`,
usually `*.fits.fz`, also written directly by astropy and many
observatory pipelines). Such an image is stored as a `BINTABLE`
extension with `ZIMAGE = T`; each row holds one compressed tile.

fixi does not support this today. Worse, `is_image_hdu` returns `false`
for these HDUs (they are `BINTABLE`), so the JS9 adapter may try to
**bin them as an event table** instead of reporting an error.

cfitsio (and therefore `fitsio`) decompresses these transparently. This
is the most visible functional gap.

Normative reference: FITS Standard 4.0, §10 "Representations of
compressed data", §10.1 (tiled image compression) and §10.2 (quantization
of floating-point data). Read it in full before implementing; this spec
summarises but the standard wins in case of doubt.

Prerequisite: spec 6 (code goes into the `fixi` library crate). Spec 2
(BLANK → NaN) should be merged too, since `ZBLANK` reuses its logic.

## Phases

- **Phase A (must have):** detection, header reconstruction,
  variable-length array (heap) reader, `NOCOMPRESS`, `GZIP_1`, `GZIP_2`,
  `RICE_1`, quantized floating-point data with `NO_DITHER`,
  `SUBTRACTIVE_DITHER_1`, `SUBTRACTIVE_DITHER_2`, `ZBLANK`.
- **Phase B:** `HCOMPRESS_1` (including `SMOOTH = 0` only; smoothing is
  optional and can return `Unsupported`), `PLIO_1`.

Until phase B is done, an HDU using `HCOMPRESS_1` or `PLIO_1` must be
listed as `CompressedImage` in the summary, and `read_image` must return
`Error::Unsupported { what: "HCOMPRESS_1" }` — never garbage, never a
table binning.

## 1. Detection

An HDU is a compressed image iff `XTENSION = 'BINTABLE'` and `ZIMAGE = T`.

- New `HduKind::CompressedImage`.
- In the summary JSON, `kind: "compressed-image"`, and `bitpix`, `naxis`,
  `axes` are taken from `ZBITPIX`, `ZNAXIS`, `ZNAXISn` (the logical
  image), not from the table's `BITPIX = 8, NAXIS = 2`.
- Add `compression: { type: "RICE_1", tile: [..], quantize: "…" | null }`
  to the summary entry of such HDUs.
- TypeScript: `FixiFitsTable.isTableHdu` must return `false` for these,
  and HDU selection in `rust-adapter-hdu.ts` must treat them as images.
  Typical `fpack` output has an **empty primary HDU** (`NAXIS = 0`) and
  the image in HDU 1: verify that `Fixi.extractHDU(source)` with no
  extension option returns that image (as JS9 does with cfitsio).
- Recognise `.fz` as a FITS file name suffix wherever file names are
  inspected.

## 2. Header reconstruction

`read_image` returns the header of the **uncompressed** image, as
cfitsio does. Starting from the table header:

| Table keyword | Becomes |
|---|---|
| `ZSIMPLE` | `SIMPLE` (and the HDU is presented as primary-like only if `ZSIMPLE` exists) |
| `ZTENSION` | `XTENSION` (default `'IMAGE'`) |
| `ZBITPIX` | `BITPIX` |
| `ZNAXIS`, `ZNAXISn` | `NAXIS`, `NAXISn` |
| `ZPCOUNT`, `ZGCOUNT` | `PCOUNT`, `GCOUNT` |
| `ZEXTEND` | `EXTEND` |
| `ZBLOCKED` | `BLOCKED` |
| `ZHECKSUM`, `ZDATASUM` | `CHECKSUM`, `DATASUM` |

Remove: `ZIMAGE`, `ZCMPTYPE`, `ZTILEn`, `ZNAMEi`, `ZVALi`, `ZMASKCMP`,
`ZQUANTIZ`, `ZDITHER0`, `ZSCALE`/`ZZERO`/`ZBLANK` keywords if they were
used as constants, and the table structure keywords (`TFIELDS`,
`TTYPEn`, `TFORMn`, `TUNITn`, `TDIMn`, `THEAP`, `NAXIS1`, `NAXIS2` of the
table, `PCOUNT`, `GCOUNT`). Everything else (WCS, observation keywords,
`BZERO`, `BSCALE`, `BLANK`, `HISTORY`, `COMMENT`) is kept in its
original order.

Keep the original table header available too (e.g. `compressedHeader` in
the meta JSON) for debugging.

## 3. Reading the table

Columns (by `TTYPEn`, case-insensitive):

| Column | Required | Content |
|---|---|---|
| `COMPRESSED_DATA` | yes | `1PB(n)` or `1QB(n)` (sometimes `1PI`, `1PJ` for some codecs): variable-length array, compressed bytes of the tile |
| `GZIP_COMPRESSED_DATA` | no | used for tiles that could not be quantized (float tiles stored losslessly with gzip) |
| `UNCOMPRESSED_DATA` | no | raw tile when compression failed |
| `ZSCALE`, `ZZERO` | for quantized floats | per-tile scale and zero (`1D`) |
| `ZBLANK` | no | per-tile null value (`1J`) |

Per-tile values may instead be given as **header keywords** `ZSCALE`,
`ZZERO`, `ZBLANK` (constant for all tiles). Column wins over keyword if
both exist.

### Variable-length arrays (heap)

Implement a reusable module `fits/heap.rs` (spec 5 reuses it):

- Descriptor for `P`: two big-endian `i32` (element count, byte offset).
  For `Q`: two big-endian `i64`.
- Heap start = data start + `THEAP` if present, otherwise data start +
  `NAXIS1 × NAXIS2` (table width × row count).
- Validate every descriptor against `PCOUNT` (heap size): out-of-range →
  `Error::Truncated`, never a panic or out-of-bounds slice.
- Element size from the type code (`B` = 1, `I` = 2, `J` = 4, `K` = 8,
  `E` = 4, `D` = 8).

### Tiles

- `ZTILEn` gives tile dimensions. Default: `ZTILE1 = ZNAXIS1`, all other
  `ZTILEn = 1` (row-by-row tiling).
- Tiles cover the image in FITS order (axis 1 fastest). Edge tiles are
  truncated to the image size.
- Row *k* of the table (1-based) is tile *k*.
- Decompress each tile to a buffer of `tile_pixel_count` values, then
  copy into the output image at the right place.

## 4. Codecs

All must be pure Rust and build for `wasm32-unknown-unknown`.

### `NOCOMPRESS`
Bytes are the tile in big-endian `ZBITPIX` format.

### `GZIP_1`
gzip (RFC 1952) stream of the tile bytes, big-endian, in the integer
format of `ZBITPIX` (or, for quantized floats, 4-byte integers). Use
`flate2` with the `rust_backend` (already a dependency).

### `GZIP_2`
Same as `GZIP_1` but bytes are **shuffled** before compression: all
most-significant bytes of every pixel first, then the next byte, etc.
Un-shuffle after inflating.

### `RICE_1`
- Parameters from `ZNAMEi`/`ZVALi`: `BLOCKSIZE` (default 32), `BYTEPIX`
  (default 4; 1, 2 or 4).
- Implement the Rice decoder natively. The algorithm: the first value of
  the tile is stored raw on `BYTEPIX` bytes; then for each block of
  `BLOCKSIZE` pixels, a block code `fs` (on `fsbits` = 3, 4 or 5 bits
  for `BYTEPIX` = 1, 2, 4) selects: all-zero differences (`fs = -1`
  after the `-1` offset), raw values (`fs = fsmax`), or Rice-coded
  differences with `fs` low bits; differences are zig-zag mapped
  (`(d >> 1) ^ -(d & 1)`) and accumulated from the previous value.
- Port faithfully from the reference implementation
  `ricecomp.c` (`fits_rdecomp`, `fits_rdecomp_short`,
  `fits_rdecomp_byte`) in cfitsio. cfitsio is distributed under a
  permissive NASA licence; if code is translated rather than rewritten,
  keep the attribution notice in the Rust file header and in
  `README.md`. Double-check `fsbits`, `fsmax` and the zero-block encoding
  against the C code — this is where ports usually go wrong.
- Decoded values are native integers (`i8`/`i16`/`i32` depending on
  `BYTEPIX`), not big-endian bytes.

### `HCOMPRESS_1` (phase B)
Parameters `SCALE` (0 = lossless) and `SMOOTH`. Port from cfitsio
`fits_hdecompress` (`decode`, `undigitize`, `hinv`). Support `SMOOTH = 0`;
`SMOOTH = 1` may return `Unsupported` initially.

### `PLIO_1` (phase B)
IRAF pixel-list encoding, used for masks (positive integers only). Port
from cfitsio `pl_l2pi`.

## 5. Quantized floating-point images

When `ZBITPIX` is -32 or -64, tiles in `COMPRESSED_DATA` hold
**integers** that must be turned back into floats:

- `ZQUANTIZ` absent or `'NO_DITHER'`:
  `F = I × ZSCALE + ZZERO`
- `'SUBTRACTIVE_DITHER_1'`:
  `F = (I − R + 0.5) × ZSCALE + ZZERO`, where `R` is the next value of
  the dithering sequence below.
- `'SUBTRACTIVE_DITHER_2'`: same as `SUBTRACTIVE_DITHER_1`, except that
  the integer `-2147483647` means **exactly 0.0** (and is not dithered).
- Integer equal to `ZBLANK` (column or keyword) → `NaN`. Default null
  value when quantizing in cfitsio is `-2147483648`; only treat it as
  null if `ZBLANK` says so.

Dithering sequence (FITS Standard §10.2.2 — check this against the
standard text):

```
N_RANDOM = 10000
a = 16807.0, m = 2147483647.0, seed = 1.0
for i in 0..N_RANDOM:
    temp = a * seed
    seed = temp - m * floor(temp / m)
    rand[i] = seed / m
# sanity check: after the loop, seed == 1043618065
```

For tile (table row) number `row` (1-based):

```
iseed    = (row - 1 + ZDITHER0 - 1) mod N_RANDOM
nextrand = floor(rand[iseed] * 500)
for each pixel of the tile, in order:
    R = rand[nextrand]
    (use R in the formula above, unless the pixel is null or the zero code)
    nextrand += 1
    if nextrand == N_RANDOM:
        iseed += 1; if iseed == N_RANDOM: iseed = 0
        nextrand = floor(rand[iseed] * 500)
```

Whether `nextrand` advances on null pixels must match cfitsio
(`unquantize_i4r4` and friends in `imcompress.c`): check and mirror it,
and cover it with a test (a tile containing nulls).

Tiles stored in `GZIP_COMPRESSED_DATA` or `UNCOMPRESSED_DATA` are
lossless floats: no quantization, read directly as big-endian floats.

After decompression, apply `BZERO`/`BSCALE`/`BLANK` of the reconstructed
header exactly as for an uncompressed image (spec 2), for integer
`ZBITPIX`.

## 6. Robustness and performance

- Every size computed from header values uses checked arithmetic; a
  hostile file must yield `Err`, never a panic or a huge allocation
  (cap allocations at the expected image size).
- Decompress tiles one by one into the final buffer; do not materialise
  all compressed tiles first.
- Log nothing; report recoverable issues as `Warning`s.
- Measure decode time for a ~80 MB (uncompressed) `RICE_1` image in Node
  and record the figure in the PR description (no hard target yet).

## 7. Fixtures and tests

Add `test/data/scripts/make-fpack-fixtures.sh`, which uses `fpack`
(from cfitsio, `apt install libcfitsio-bin`) on existing fixtures, and
commit its outputs to `test/data/compressed/tiles/`:

| Fixture | Command (indicative) | Purpose |
|---|---|---|
| `M31.rice.fits.fz` | `fpack -r` | `RICE_1`, integer |
| `M31.gzip1.fits.fz` | `fpack -g` | `GZIP_1` |
| `M31.gzip2.fits.fz` | `fpack -g2` | `GZIP_2` |
| `M31.none.fits.fz` | `fpack -d`… or `NOCOMPRESS` via astropy | `NOCOMPRESS` |
| `float.q4.d1.fits.fz` | `fpack -q 4` on a float image | `SUBTRACTIVE_DITHER_1` |
| `float.q4.d2.fits.fz` | `fpack -q 4 -qz` | `SUBTRACTIVE_DITHER_2` |
| `float.q4.nodither.fits.fz` | `fpack -q 4 -qn` (check flag) | `NO_DITHER` |
| `float.lossless.fits.fz` | `fpack -q 0` | `GZIP_COMPRESSED_DATA` path |
| `withnulls.rice.fits.fz` | build from a float image containing NaN | `ZBLANK` |
| `tiles2d.rice.fits.fz` | `fpack -r -t 64,64` | 2-D tiles, edge tiles |
| `M31.hcomp.fits.fz` | `fpack -h` | phase B |
| `mask.plio.fits.fz` | `fpack -p` on a small integer mask | phase B |

Use a cropped float image (e.g. from `WEO-M57-Ha-raw-crop.fits`
converted to `BITPIX = -32`) to keep sizes small. For each fixture also
commit the `funpack` output, or rely on the cross-check crate.

Tests:

- Rust unit tests: dithering table sanity value (`1043618065`); Rice
  decoder on hand-crafted streams (all-zero block, raw block, normal
  block, `BYTEPIX` 1/2/4); `GZIP_2` un-shuffle; heap descriptor bounds
  checks (`P` and `Q`).
- `fixi-crosscheck`: for every fixture, pixels from `fixi` must equal
  cfitsio's (via `fitsio`): **bit-identical** for lossless codecs and for
  quantized floats (same algorithm, same f32 result; if a few values
  differ by 1 ulp, document why), same NaN mask.
- Node: `Fixi.inspectFITS` lists the compressed HDU as an image with the
  right axes; `Fixi.extractHDU` on each fixture returns the same pixels
  as on the uncompressed original (lossless cases); an `HCOMPRESS_1`
  fixture before phase B gives a clear error.
- Regression: the JS9 adapter never routes a `ZIMAGE = T` HDU to table
  binning.

## Acceptance criteria (phase A)

- All phase A fixtures decode and match cfitsio.
- Truncated / corrupted versions of each fixture (cut at random offsets,
  flipped bytes in the heap) yield errors, no panic.
- README "Current Status" lists the supported codecs.
