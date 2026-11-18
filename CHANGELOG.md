# Changelog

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
