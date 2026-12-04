# Spec 12 — Exact celestial WCS in wcs-lite

## Context

`src/wcs-lite.ts` stands in for WCSLIB in the JS9 adapter (`initwcs`,
`pix2wcs`, `wcs2pix`, `wcssys`, `wcsunits`, `wcsinfo`). Up to 0.23 it was a
linear transform: `lon = CRVAL1 + CD · (p - CRPIX)`, with no projection, no
cos δ, no distortion. Coordinates were right at the reference pixel only:
on a 1°-wide TAN field at δ = 60° the error at the edge is several
arcminutes, and near a pole the coordinates are meaningless. It also
ignored `PC` matrices, `LONPOLE`, galactic and ecliptic axes (labelled
FK5), and `wcssys` changed the label of the coordinates without converting
them.

## Goal

The adapter's coordinates are exact for the projections real images use,
and refused (no WCS) for anything it cannot do exactly. Same API, same
string formats.

## Behaviour

- **Linear part**: `CDi_j`; else `PCi_j × CDELTi`; else `CDELTi` with
  `CROTA2`. A celestial header with neither `CD` nor `CDELT` gets no WCS.
- **SIP** (`-SIP` suffix): `A`/`B` forward; `AP`/`BP` for the inverse when
  present, else fixed-point iteration on `A`/`B`.
- **Projections** (FITS WCS paper II): zenithal `TAN`, `SIN`, `ARC`, `STG`,
  `ZEA`; cylindrical `CAR`, `CEA` (`PV2_1` = λ), `MER`, `SFL`; `AIT`. The
  native pole from `LONPOLE` / `LATPOLE` and their defaults (§2.4).
- **No WCS** (`initwcs` returns 0) for: any other projection, any other
  distortion suffix (`TPV`, `ZPX`, `-TAB`…), generalised SIN (`PV2_1`,
  `PV2_2`), a non-default reference point (`PV1_1`, `PV1_2`, `PV1_3`),
  mismatched or unpaired celestial axes.
- **Axes that are not celestial** (no `CTYPE`, `LINEAR`, …): the linear
  transform, system `linear`, as before.
- **Swapped axes** (`CTYPE1 = DEC--…`): coordinates still come out as
  longitude then latitude.
- **Systems**: the native one from the header (`GLON`/`GLAT` galactic,
  `ELON`/`ELAT` ecliptic; `RADESYS`, `EQUINOX`; neither: ICRS, paper II
  §3.1). `wcssys(id, s)` converts between ICRS, FK5 (any equinox, IAU 1976
  precession), galactic and ecliptic (mean J2000), and refuses (keeps the
  current system) what it cannot do exactly here: FK4 to or from anything
  else. ICRS and FK5 J2000 are taken as identical (0.02″ apart).
- **Off the projection** (beyond an all-sky map's edge, the far side of a
  TAN projection): `pix2wcs` / `wcs2pix` return an empty string, which
  JS9's callers trim and split like any other; `null` stays for a bad
  handle or arguments.
- `wcsinfo` also returns `equinox`; `radecsys` is the native system.

## Tests

`test/wcs.test.js` against astropy (WCSLIB):
`test/data/wcs/astropy-cases.json`, written by
`test/data/scripts/make-wcs-cases.py`. Pixel → sky within 0.01″ (the
6-decimal output), sky → pixel within 1e-4 px (0.05 px with `AP`/`BP`),
other systems within 0.1″ (astropy's ICRS/FK5 frame bias and IAU 2006
obliquity), plus the refused headers, FK4, linear axes and the far side of
TAN.
