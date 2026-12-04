# Fixture Data

This directory contains a compact, representative set of real-world FITS/XISF files for local development and conformance testing.

## Provenance

All fixtures were copied from local source files under:

- `/Users/onekiloparsec/data/`

## Selection policy

- Prefer small files for fast tests.
- Include at least one raw FITS image, one `.fts` variant, compressed FITS samples, and one XISF sample.
- Keep hashes to detect accidental fixture drift.

## Fixture manifest

| File | Kind | Size (bytes) | SHA256 |
|---|---:|---:|---|
| `fits/U10320.fits` | fits | 14400 | `b8c418e932319971f1d1863bfbc3cd463eeafbbb7947f08527b63445e4366f50` |
| `fits/arc001.fts` | fits | 23040 | `e9d9ca1fccc5c29bfa2f851866564e4b37698676b9e0865a4ed3fa21dae2225b` |
| `fits/M31.fits` | fits | 43200 | `6fa2bdb70fc3cedb02bb80cb03eeae6e85de4e875a9d52d670e5e0d88daaef3d` |
| `fits/WFPC2ASSNu5780205bx.fits` | fits | 63360 | `9851bc2bf9a42008ea606ec532d04900b60865daaff2f233e5c8565dac56ad5f` |
| `fits/WEO-M57-Ha-raw-crop.fits` | fits | 2102400 | `4dd4bdb0542849404f1a0be3b020fbed0530f4aea8eba239b21cdae8676d949f` |
| `fits/bayer-rggb.fits` | fits | 11520 | `0c398082f9ee6879093a80c717d682a5e6a5d9dd13efd0362fdda7645042728d` |
| `fits/blank-i16.fits` | fits | 11520 | `bfcbca1fd8012e776437077c666dc2bb6b52193f013e7cfdc1af74b412c2c53c` |
| `compressed/V10320.fits.gz` | gzip | 7503 | `3a1617398519f5c5c5f5f93172ef75cacfcd0cf9a0f9e36daedd1be2c642b380` |
| `compressed/W10320.fits.bz2` | bzip2 | 7816 | `3874ae271ca2d1cdb85d1f5310c6a0d774403c2b11e5efc8c3f89e5e65598ccd` |
| `compressed/X10320.fits.Z` | compress | 9684 | `1d1b7cc8a1c85e58468794d1afad9c03a0edae11468af23b5089216d9f00466f` |
| `xisf/MasterDark480s2x2.xisf` | xisf | 16961792 | `73bb5e0e4090f889b57635c7eaa9fbd0987b6950308e096cb1166464fd089d03` |

## Generated fixtures

- `compressed/X10320.fits.Z`: `fits/U10320.fits` through macOS `compress`
  (`compress -c test/data/fits/U10320.fits > test/data/compressed/X10320.fits.Z`).
- `wcs/astropy-cases.json`, `wcs/projection-cases.json`, `wcs/iraf-cases.json`:
  reference coordinates from astropy 8 (WCSLIB 8.6), by the scripts named
  in their headers (`uv run --with astropy --with numpy python …`).

- `fits/bayer-rggb.fits`: synthetic raw colour frame, 64x48 unsigned
  16-bit, `BAYERPAT = 'RGGB'`, `ROWORDER = 'BOTTOM-UP'` and a TAN WCS. Each
  pixel samples one of three linear planes (R = 1000 + 10x, G = 2000 + 5y,
  B = 3000 + 3x + 2y), so bilinear debayering gives them back exactly away
  from the borders. Built by `makeBayerFITS()` in
  `test/helpers/fits-builders.js`; regenerate with
  `node test/data/scripts/make-bayer-fixture.js` (`test/bayer.test.js` fails
  if the committed file is stale).

- `fits/blank-i16.fits`: synthetic 64x64 `BITPIX = 16` image with
  `BLANK = -32768` on four pixels and one Gaussian star. Built by
  `makeBlankI16FITS()` in `test/helpers/fits-builders.js`; regenerate with
  `node test/data/scripts/make-blank-i16.js` (`test/blank.test.js` fails if
  the committed file is stale).
- `compressed/tiles/*.fz`: tile-compressed images written by `fpack`
  (cfitsio 4.6), and in `compressed/tiles/src/` the uncompressed images they
  were packed from (300x200 crops of `fits/WEO-M57-Ha-raw-crop.fits` as
  int16, int16 with BLANK, float32, float32 with NaN and zeros, plus a small
  int16 mask). Regenerate with `sh test/data/scripts/make-fpack-fixtures.sh`
  (`brew install cfitsio` or `apt install libcfitsio-bin`); the script lists
  the fpack flags behind every file. Quantized fixtures use the fixed
  dithering seed 42 so they are reproducible; fpack still stamps a date in
  the CHECKSUM card, so regenerating rewrites those cards in every file.
  `int16.hcomp.s4.smooth.fits.fz` is `int16.hcomp.s4.fits.fz` with
  `ZVAL2` (SMOOTH) patched to 1, since fpack never writes it.
- `fits/cube-5.fits`: synthetic 40 x 30 x 5 cube (BITPIX 16, BZERO 32768,
  TAN WCS); plane k holds `1000 + 100 k + x + 40 y`. Built by
  `makeCubeFITS()` in `test/helpers/fits-builders.js`, written by
  `node test/data/scripts/make-blank-i16.js`.
  `compressed/tiles/cube.rice.fits.fz` is that cube packed in 16 x 12 x 1
  tiles (`make-fpack-fixtures.sh`).
- `tables/*.fits`: synthetic tables written by
  `node test/data/scripts/make-table-fixtures.js` (all pass `fitsverify`).
  `events.fits`: 5000 events (TIME, X, Y, PHA, PI, CCD_ID, GRADE, FLAG,
  NAME, STATUS) with `TLMIN` / `TLMAX` and `TC*` WCS keywords on X / Y.
  `columns.fits`: one column of each binary type (L, 12X, B, I with `TZERO
  32768`, J with `TNULL` / `TSCAL` / `TZERO`, K, E, D, C, M, 4A, 3J, 6E with
  `TDIM (3,2)`, 1PJ and 1QD variable-length arrays). `ascii.fits`: an ASCII
  table (`A10`, `I6` with a `******` null, `F8.3`, `E12.4`, `D15.7`).

- `wcs/astropy-cases.json`: reference coordinates for `test/wcs.test.js`,
  computed with astropy (WCSLIB) by
  `python test/data/scripts/make-wcs-cases.py test/data/wcs/astropy-cases.json`:
  16 synthetic headers (TAN, TAN-SIP with and without AP/BP, PC, CROTA2,
  a pole in the field, FK5 J2015, SIN, ARC, STG, ZEA galactic, CAR, CEA,
  MER, SFL, AIT, swapped axes), pixel -> sky at six pixels each, the same
  in other systems, and six headers that must get no WCS. No image data.

| File | Size (bytes) | SHA256 |
|---|---:|---|
| `tables/events.fits` | 204480 | `e5b87746a4c430faf9b53fcbcffc422c27f4b419b45294e2fc3988d6b1f11396` |
| `tables/columns.fits` | 14400 | `171b4f684770ba3d0adf55fdb29e8b4099f480f8e17f8411c95fa9caf14165d2` |
| `tables/ascii.fits` | 8640 | `ef1191f636f9c431bb712c18f20858be2d6188842e4e4ff623e8331835123c94` |

- `snapshots/tables-v1.json`: what the 0.14 TypeScript table code produced
  (binned image, header cards, table metadata) for the cases in
  `test/helpers/table-cases.js`, recorded by
  `node test/data/scripts/record-table-golden.js` run with a `dist/` built
  from 0.14.0.
  `test/table-golden.test.js` compares the Rust binning against it. It is a
  record of the old behaviour: do not regenerate it from a newer build.
- `fits/header-conventions.fits`: synthetic 3 x 1 `BITPIX = 64` image with
  `BZERO = 9223372036854775808` (pixels 0, 1, 2^64 - 1 under the unsigned
  convention) whose header exercises spec 4: a long string over three
  `CONTINUE` cards, a complex value, an undefined value, quotes and slashes
  in a string, a `D` exponent, `HIERARCH` cards with and without blanks
  around `=`, `HISTORY` / `COMMENT` and a blank card. Written by
  `node test/data/scripts/make-header-fixture.js`; passes `fitsverify`.
  `fits/arc001.fts` serves as the real ESO (`HIERARCH`) header.

| File | Size (bytes) | SHA256 |
|---|---:|---|
| `fits/header-conventions.fits` | 5760 | `1bb51a0c0081a0b714704da130077ecdc95bbcfd8e5822b0cb06a03fd9ef7020` |
