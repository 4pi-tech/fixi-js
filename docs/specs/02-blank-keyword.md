# Spec 2 — Honour `BLANK` and propagate NaN

## Context

`fits.rs::decode_image_hdu` applies `BZERO`/`BSCALE` to every pixel but
ignores the `BLANK` keyword. In integer images, pixels equal to `BLANK`
are "undefined" (FITS Standard 4.0 §4.4.2.5), but fixi currently returns
them as real values (typically -32768 or 0 after scaling). Consequences:
wrong `dmin`/`dmax`, wrong zscale, spurious detections in photometry.

`photometry.rs` has no NaN handling at all today (no `is_finite` /
`is_nan` anywhere), so even float images with NaN pixels are at risk.

This spec can be implemented on the current code base, before spec 6.

## Goal

1. Integer pixels equal to `BLANK` become `NaN` in the decoded output.
2. NaN pixels (from `BLANK` or already NaN in float images) are ignored
   consistently by every computation: min/max, zscale, star metrics.
3. Anomalies are reported as warnings, not hidden.

## Behaviour

### Where `BLANK` applies

- Only when `BITPIX` ∈ {8, 16, 32, 64}.
- Comparison is made on the **raw stored integer**, before `BZERO` and
  `BSCALE` are applied.
- Read `BLANK` as `i64`. Any raw value equal to it → output `NaN`.

### Edge cases

| Situation | strict mode | compat mode |
|---|---|---|
| `BLANK` present, `BITPIX` is -32 or -64 | ignore, warning `blank_on_float_image` | same |
| `BLANK` value not an integer (string, float) | error `InvalidKeyword { key: "BLANK" }` | ignore, warning `invalid_blank` |
| `BLANK` outside the range of the `BITPIX` type (e.g. 70000 with `BITPIX = 16`) | ignore, warning `blank_out_of_range` | same |
| `BLANK` absent | nothing | nothing |

### Output metadata

Add to the image meta JSON (and the corresponding TypeScript type
`FixiImageResult`):

- `blankCount: number` — number of pixels turned into NaN by `BLANK`.
- `nanCount: number` — total number of NaN pixels in the output
  (includes `blankCount` and NaN already present in float data).
- `warnings: { code: string, message: string }[]` — empty array if none.

`dmin` / `dmax` are computed over finite values only. If no finite value
exists, both are `NaN` in Rust and serialised as `null` in JSON (JSON has
no NaN — check that `header_value_to_json` and the meta serialisation
never emit a bare `NaN`, which would make `JSON.parse` fail).

### XISF

XISF has no `BLANK` concept. If an XISF file carries a `<FITSKeyword
name="BLANK">`, **do not** apply it (it describes an original FITS file,
not the XISF sample encoding). Do add `nanCount` and `warnings` to XISF
results for API consistency.

### NaN propagation in computations

- **zscale** (`zscale.rs`): already filters non-finite samples at lines
  ~121 and ~134. Add a unit test proving an image that is 50 % NaN gives
  the same `z1`/`z2` as the finite half alone.
- **Star metrics** (`photometry.rs`), must be fixed:
  - Background median and MAD: computed on finite pixels only.
  - Thresholding: a NaN pixel is never above threshold.
  - Connected components: NaN pixels are not part of any component.
  - Centroid, flux, HFR, second moments: if any pixel inside the
    aperture of a candidate is NaN, **reject the star** (do not
    interpolate). Count these rejections in a new metrics field
    `rejectedNaN: number`.
  - If fewer than 16 finite pixels exist, return an empty result with a
    warning, not an error.
- **TypeScript fallbacks** (`rust-adapter-zscale.ts` and any TS-side
  min/max): apply the same rule.

## Implementation notes

- In `decode_image_hdu`, read `BLANK` once before the loop. Inside the
  loop, compare the raw integer (before converting to f64) — this needs
  the integer value, so either have `decode_scalar` return an enum or
  (better, and aligned with spec 9) split the loop per `BITPIX`.
- Do not rely on `scaled as f32` to "accidentally" produce NaN.
- Keep `FIXI_ORIG_BITPIX` as is.

## Tests

Rust unit tests (`fits.rs`):

- `BITPIX = 16`, `BLANK = -32768`, 3 blank pixels among 100 → exactly 3
  NaN, `blankCount = 3`, `dmin`/`dmax` from the other 97.
- Same with `BZERO = 32768` (unsigned convention): `BLANK` compared on
  the raw signed value, not the scaled one.
- `BITPIX = 8`, `BITPIX = 32`, `BITPIX = 64` each with one blank pixel.
- `BITPIX = -32` with `BLANK` → no NaN introduced, one warning.
- `BLANK = 'abc'` → error in strict, warning in compat.
- All pixels blank → `dmin`/`dmax` serialise as `null`, JSON parses.

Rust unit tests (`photometry.rs`):

- Synthetic field of 20 Gaussian stars, then set a 30×30 block to NaN
  far from stars → identical star list (± 1e-6) to the field without
  NaN.
- One star with a NaN pixel at its centre → that star rejected,
  `rejectedNaN = 1`, the others unchanged.
- Image with all NaN → empty result, warning, no panic.

Node tests: add a fixture `test/data/fits/blank-i16.fits` (small, built by
`test/helpers/fits-builders.js` and committed) and check through the
public `Fixi` API that `image` contains NaN at the expected indexes and
that `computeZscale` / `computeStarMetrics` still run.

Cross-check (once spec 6 exists): compare the NaN mask with cfitsio
reading the same file via `fitsio` (`read_image` with null checking).

## Acceptance criteria

- All tests above pass; existing tests unchanged.
- No `NaN` literal ever appears in any JSON emitted by the WASM module.
- `CHANGELOG.md` created, entry for this change.
