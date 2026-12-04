# Spec 13 — Every projection, TPV, TNX / ZPX, and .Z input

## Context

Spec 12 made wcs-lite exact for ten projections and SIP, and refused the
rest. JS9's original WCS (WCSLIB, compiled to WASM) and DS9 (AST) read every
projection of FITS WCS paper II and the common distortions: a radio map in
ZPN or AZP, a HEALPix map, a SCAMP (TPV) or IRAF (TNX) solution got no
coordinates here. ESO's archive serves its raw frames as `.fits.Z` (Unix
`compress`), which fixi could not read at all.

## Goal

The projections and distortions JS9 / DS9 read, exactly; `.Z` files read
like gzip ones.

## Behaviour

- **Projections** (`src/wcs-projections.ts`): AZP, SZP, TAN, STG, SIN
  (generalised, `PV2_1` / `PV2_2`), NCP (legacy: SIN with η = cot δ0), ARC,
  ZPN (`PV2_0…20`), ZEA, AIR, CYP, CEA, CAR, MER, SFL / GLS, PAR, MOL, AIT,
  COP, COE, COD, COO, BON, PCO, TSC, CSC, QSC, HPX (`PV2_1` = H, `PV2_2` =
  K), XPH. Parameters and defaults as WCSLIB, which also decides what is
  "off the projection" (perspective overlap and divergence, conic and HPX
  bounds). Where WCSLIB has no explicit bound, a point is on the
  projection when the plane leads back to it.
- **Reference point**: `PVj_1` / `PVj_2` of the longitude axis (φ0, θ0)
  move the native pole; like WCSLIB (`celprm.offset` false) the plane is
  not shifted. `PVj_3` / `PVj_4` stand for `LONPOLE` / `LATPOLE` when those
  are absent. Default `LONPOLE`: φ0, plus 180° when δ0 < θ0.
- **Distortions** (`src/wcs-distortions.ts`), on intermediate world
  coordinates (degrees):
  - `-SIP` with any projection (was TAN only in practice);
  - `TPV`: `PV1_0…39`, `PV2_0…39` (terms in ξ, η and odd powers of r; the
    second axis takes its arguments swapped);
  - `TNX` (TAN) and `ZPX` (ZPN): IRAF's `lngcor` / `latcor` surfaces from
    the `WAT1_` / `WAT2_` cards (Chebyshev, Legendre or power series;
    none, half or full cross terms), added to ξ and η; ZPX's coefficients
    from `PV2_m`, else the WAT cards' `projpm`. The WAT text is rebuilt
    from 68-character pieces (the header reader trims a piece's trailing
    space, which may separate two numbers). A surface that cannot be read
    gives no WCS.
  - Inverses by Newton iterations.
- **Precision**: latitudes in the native ↔ celestial rotations come from
  atan2 of the whole vector, not asin of its z (asin lost ~1e-8° near the
  reference point of a zenithal projection).
- **Still refused**: `-TAB`, unknown projection codes, mismatched axes,
  distortions with swapped axes, FK4 conversions (FK4 coordinates are
  given as they are).
- **`Fixi.wcs.celestial(header)`**: the same WCS for callers outside JS9
  (Astro-Frames' overlays, its Shelf indexer): projection and distortion
  names, frame and equinox, `pixToWorld` / `worldToPix` in the header's
  frame, `convert` to ICRS / FK5 / galactic / ecliptic, the linear part.
  `Fixi.wcs.projections` lists the codes.
- **`.Z` input** (`src/compress-z.ts`): magic `1F 9D`, decoded in
  TypeScript (ncompress: 9–16-bit codes, block mode, groups of eight)
  wherever gzip and bzip2 are (`readImage`, `inspectFITS`, the JS9
  adapter). `Fixi.open` refuses it like gzip (no partial reads).

## Tests

- `test/wcs-projections.test.js`: each projection alone against WCSLIB's
  own routines (astropy's `Prjprm`), 43 parameter sets, ~14 000 points
  both ways, rejected points included, to 1e-8° (CSC: 5e-5°, its fits
  are evaluated in single precision by WCSLIB). One known difference:
  WCSLIB's PCO inverse rejects the central meridian (x = 0; its root
  search divides 0 by 0); fixi gives those points.
  `test/data/scripts/make-projection-cases.py`.
- `test/wcs.test.js`: whole headers against astropy, every projection,
  PV parameters, a moved reference point, LONPOLE / LATPOLE, TPV; IRAF
  TNX / ZPX against an independent evaluation (numpy's Chebyshev /
  Legendre bases, astropy for the projection: WCSLIB and AST do not apply
  them), `test/data/scripts/make-iraf-cases.py`.
- `test/compress-z.test.js`: `compressed/X10320.fits.Z` (made by macOS
  `compress`) reads as `fits/U10320.fits`; when `compress` exists, a 2 MB
  frame packed on the spot (16-bit codes, table clears).
