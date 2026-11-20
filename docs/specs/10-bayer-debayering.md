# Spec 10 — Bayer (CFA) frames: detection and debayering

## Context

One-shot-colour cameras (ZWO ASI…MC, QHY…C, DSLRs converted to FITS)
write the raw sensor mosaic: a 2-D image where each pixel sits behind a
red, green or blue filter, in a repeating 2 × 2 pattern given by
`BAYERPAT` (FITS) or a `ColorFilterArray` element (XISF). fixi returns it
as a plain grey image today, and nothing downstream knows better:

- JS9 draws one pixel in N when zoomed out, so a fitted frame lands on a
  different mix of R, G and B at each zoom: a moiré, or a near-white frame
  that changes on resize (seen on astro-frames.io with a ZWO ASIAIR
  frame of M27, 4144 × 2822, `BAYERPAT = 'RGGB'`).
- zscale samples a regular grid of the mosaic and puts its limits below
  the median of the green pixels.

No Bayer term appears anywhere in fixi or js9 today.

## Goal

1. Report the colour filter array of an image (pattern, offsets, where
   it came from) in every read, debayered or not.
2. On request, return a debayered RGB image: one `Image` with three
   planes, by bilinear interpolation (full resolution) or superpixel
   (2 × 2 → one RGB pixel, half resolution).
3. JS9 shows such a frame as one colour image (js9 side, see below).

Out of scope: better interpolations (VNG, AHD, RCD), X-Trans and other
non-2 × 2 arrays (detected, reported, not debayered), white balance
(left to the display stretch), colour calibration.

## Which pixel the pattern names

`BAYERPAT` names the filters of the 2 × 2 cell that starts at the
**first stored pixel** (FITS pixel 1,1; XISF pixel 0,0), read along the
first axis then the second: `RGGB` means (0,0)=R, (1,0)=G, (0,1)=G,
(1,1)=B with (x, y) in storage order. `XBAYROFF` / `YBAYROFF` shift the
cell: the filter of stored pixel (x, y) is the pattern's entry at
((x + XBAYROFF) mod 2, (y + YBAYROFF) mod 2).

`ROWORDER` (`TOP-DOWN` / `BOTTOM-UP`) is reported but does **not**
change the pattern: fixi never reorders rows, and the pattern describes
the rows as stored. Software that flips a `TOP-DOWN` frame for display
(Siril) has to flip the pattern with it; fixi has nothing to correct.
Checked on the ASIAIR M27 frame (no `ROWORDER`): `RGGB` from the first
stored pixel gives the expected teal O III core and red H-alpha edges,
the row-flipped reading (`GBRG`) turns the core magenta.

Writers disagree in practice, so a read can override the header with an
explicit pattern (`cfaPattern`, below).

## Detection (library crate)

New module `fixi::cfa`:

```rust
pub enum CfaPattern { Rggb, Bggr, Grbg, Gbrg }          // FromStr / Display, case-insensitive
pub enum CfaSource { Header, Xisf, Override }
pub struct Cfa {
    pub pattern: CfaPattern,     // as written
    pub x_offset: u32,           // 0 or 1
    pub y_offset: u32,
    pub row_order: Option<String>,
    pub source: CfaSource,
}
impl Cfa {
    pub fn effective(&self) -> CfaPattern;               // pattern with offsets folded in
    pub fn channel_at(&self, x: usize, y: usize) -> Channel;  // Channel::{R, G, B}
}
pub fn detect(header: &Header, xisf_cfa: Option<&XisfCfa>) -> Result<Option<Cfa>, ...>
```

- FITS: `BAYERPAT` (string, also accepted with trailing spaces or as
  `COLORTYP`-style values `'RGGB'`), `XBAYROFF`, `YBAYROFF` (integers,
  default 0, taken mod 2), `ROWORDER`.
- XISF: the `<ColorFilterArray pattern="RGGB" width="2" height="2"/>`
  child of `<Image>` is parsed (it is ignored today). A `BAYERPAT`
  FITSKeyword in the XISF header is used when the element is absent.
- Only images with `NAXIS = 2` (one XISF channel) carry a CFA. A
  `BAYERPAT` on a cube or on a multi-channel XISF image is reported as a
  warning `cfa-ignored` and ignored.
- An unknown pattern (`'CYGM'`, a 6 × 6 X-Trans string, a malformed
  value) is a warning `cfa-unsupported` naming the HDU and the keyword;
  the image reads as before.

`Image` gains `cfa: Option<Cfa>`, filled on every read, debayered or not.

## Debayering

`ReadOptions` gains:

```rust
pub debayer: Option<Debayer>,           // None: raw mosaic, as today
pub cfa_pattern: Option<CfaPattern>,    // override the header (source = Override)

pub enum Debayer { Bilinear, Superpixel }
```

When `debayer` is set and the image has a supported CFA (or an
override), `read_image` returns:

- `shape = [w, h, 3]` (bilinear) or `[w / 2, h / 2, 3]` (superpixel,
  odd last row/column dropped), `naxis = 3`, planes in R, G, B order,
  axis 1 fastest (a FITS cube layout).
- Output type F32 or F64 as requested; `Native` with `debayer` is an
  `InvalidArgument` error (interpolated values are not integers).
- `min` / `max` / `nan_count` over the three planes.
- Header: `NAXIS = 3`, `NAXIS1/2` updated, `NAXIS3 = 3`,
  `CTYPE3 = 'RGB'`, `BAYERPAT` / `XBAYROFF` / `YBAYROFF` removed,
  `FIXI_CFA = 'RGGB'` (the effective pattern), `FIXI_DEBAYER =
  'BILINEAR' | 'SUPERPIXEL'`, `FIXI_COLORSPACE = 'RGB'` (the keyword
  XISF RGB channels already use). Superpixel updates the WCS as a 2 × 2
  average: `CRPIXn' = (CRPIXn + 0.5) / 2`, `CDELTn` and `CDi_j` doubled,
  `LTV`/`LTM` as for a stride of 2.
- `debayer` with no CFA (and no override): the image is returned as if
  `debayer` were not set, no warning (callers can ask for it on every
  read).
- Combined with `region`: allowed; the region start's parity is folded
  into the pattern, and a superpixel region is rounded outward to even
  bounds. Combined with `stride` or `thumbnail`: `InvalidArgument` in
  this spec.

Algorithms, on the physical (scaled, BLANK → NaN) values:

- **Superpixel**: R and B are the single pixel of their colour in the
  cell, G the mean of the two greens.
- **Bilinear**: the pixel's own colour is kept; a missing colour is the
  mean of the 2 or 4 nearest pixels of that colour (horizontal/vertical
  neighbours for G, the two same-row/same-column or four diagonal
  neighbours for R and B). At the borders only in-bounds neighbours
  count. NaN neighbours are skipped; with none left the value is NaN.

Both run once over the mosaic, monomorphised per output type, no
`unsafe`, no per-pixel dispatch (spec 9's rules).

## WASM and TypeScript

- Options JSON: `"debayer": "bilinear" | "superpixel"`,
  `"cfaPattern": "RGGB" | …`. Unknown values are an `InvalidArgument`.
- Meta JSON: `cfa: { pattern, effective, xOffset, yOffset, rowOrder,
  source }` when present; `color: "rgb"` when debayered.
- `FixiReadImageOptions.debayer`, `.cfaPattern`; `FixiTypedImage.cfa`,
  `.color` (additive).
- JS9 adapter: `configureForJS9` accepts `debayer` (`"bilinear"` by
  default, `"superpixel"` or `"none"`), overridable per load in the
  options JS9 passes to `handleFITSFile` / `getFITSImage`. A debayered
  frame becomes a JS9 HDU with `naxis: 3`, `axis: [0, w, h, 3]`,
  `color: "rgb"` and the cube in `image`; a frame without CFA is
  unchanged. The HDU also carries `cfa` either way.

## JS9 (js9 repository, separate change)

- `JS9.Image` treats an HDU with `color: "rgb"` as one colour image:
  `raw.data` holds the three planes, `raw.width` / `raw.height` the
  plane size, `raw.color = "rgb"`.
- Rendering: each plane is scaled with the image's scale function and
  its own limits, then drawn as R, G and B; the colormap does not apply
  (shown as "rgb", not changeable). zscale / minmax / zmax compute
  **per-channel limits** (an automatic colour balance for raw frames);
  explicit `scalemin` / `scalemax` apply to all three planes.
- Pixel values, the magnifier, regions and WCS work on the plane
  geometry; pixel readout reports R, G, B.
- `JS9.Load` / `imageOpts` accept `debayer` and pass it to the adapter.
- Out of scope there: generic 3-plane cubes as colour.
- Follow-up (0.20.0): XISF RGB images, listed as one logical HDU per
  channel, are read whole with `combine_rgb` / `combineRgb` and reach JS9
  as the same kind of colour HDU (on by default in the JS9 adapter).

## Tests

- Rust unit tests (library): pattern parsing (every pattern, case,
  trailing spaces, unknown values → warning), offsets folded into the
  effective pattern, `channel_at` over a 4 × 4 grid; superpixel and
  bilinear on a synthetic mosaic built from known R, G, B planes
  (constant planes come back exactly; a linear ramp per plane comes back
  exactly away from the borders for bilinear); NaN neighbours; odd
  dimensions; region parity; header and WCS rewrite; `Native` and
  `stride` with `debayer` rejected; cube with `BAYERPAT` → warning.
- XISF: `ColorFilterArray` parsed from a synthetic document, FITSKeyword
  fallback.
- WASM ABI test: options JSON round trip, meta JSON `cfa` / `color`.
- Node test `test/bayer.test.js`: a small synthetic RGGB fixture
  (`test/data/fits/bayer-rggb.fits`, generated by
  `test/data/scripts/make-bayer-fixture.js`, documented in
  `test/data/README.md`) read raw, bilinear and superpixel through
  `Fixi.readImage` and through the JS9 adapter.

## Versioning

fixi-js 0.19.0; CHANGELOG entry. js9 bumps its fixi dependency in the
release that ships the colour rendering.
