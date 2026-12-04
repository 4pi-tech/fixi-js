# Reference values for IRAF's TNX and ZPX distortions (test/wcs.test.js).
# Neither WCSLIB nor AST applies them, so this evaluates the definition
# independently: IRAF's surfaces (numpy's Chebyshev / Legendre bases),
# added to the intermediate coordinates, then astropy (WCSLIB) for the
# TAN or ZPN projection.
# python test/data/scripts/make-iraf-cases.py test/data/wcs/iraf-cases.json
import json, sys, warnings
import numpy as np
from numpy.polynomial import chebyshev, legendre
from astropy.io import fits
from astropy.wcs import WCS
warnings.simplefilter('ignore')

def surface(vals, x, y):
    t, xo, yo, xt = (int(v) for v in vals[:4])
    xmin, xmax, ymin, ymax = vals[4:8]
    coeff = vals[8:]
    if t in (1, 2):
        x = (2 * x - (xmax + xmin)) / (xmax - xmin)
        y = (2 * y - (ymax + ymin)) / (ymax - ymin)
    def b(k, v):
        unit = [0] * k + [1]
        return {1: chebyshev.chebval, 2: legendre.legval, 3: lambda v, c: v ** k}[t](v, unit)
    terms = [(i, j) for j in range(yo) for i in range(xo)
             if xt == 1 or (xt == 0 and (i == 0 or j == 0)) or (xt == 2 and i + j <= max(xo, yo) - 1)]
    assert len(coeff) == len(terms), (len(coeff), len(terms))
    return sum(c * b(i, x) * b(j, y) for c, (i, j) in zip(coeff, terms))

def wat(text):
    # IRAF's 68-character pieces.
    return [text[k:k + 68] for k in range(0, len(text), 68)]

def fmt(vals):
    return ' '.join(repr(float(v)) for v in vals)

cases = []
def add(name, code, base, lng, lat, pv=None, projp=None):
    w, h = 2048, 4096
    hdr = {'CTYPE1': 'RA---' + code, 'CTYPE2': 'DEC--' + code, 'CRPIX1': 1024.5, 'CRPIX2': 2100.25, 'CRVAL1': 150.3, 'CRVAL2': 2.1,
           'CD1_1': -7.2e-5, 'CD1_2': 3e-7, 'CD2_1': -2e-7, 'CD2_2': 7.2e-5, 'RADESYS': 'ICRS', 'WAT0_001': 'system=image'}
    for m, v in (pv or {}).items(): hdr[f'PV2_{m}'] = v
    extra = ' ' + ' '.join(f'projp{m} = {v!r}' for m, v in (projp or {}).items()) if projp else ''
    t1 = f'wtype={code.lower()} axtype=ra{extra} lngcor = "{fmt(lng)} "'
    t2 = f'wtype={code.lower()} axtype=dec{extra} latcor = "{fmt(lat)} "'
    for axis, text in ((1, t1), (2, t2)):
        for k, piece in enumerate(wat(text), 1):
            hdr[f'WAT{axis}_{k:03d}'] = piece
    # astropy for the projection alone: identity pixel scale, same reference point.
    H = fits.Header(); H['NAXIS'] = 2; H['NAXIS1'] = 10; H['NAXIS2'] = 10
    for k, v in {'CTYPE1': 'RA---' + base, 'CTYPE2': 'DEC--' + base, 'CRPIX1': 0.0, 'CRPIX2': 0.0, 'CRVAL1': hdr['CRVAL1'], 'CRVAL2': hdr['CRVAL2'], 'CDELT1': 1.0, 'CDELT2': 1.0}.items(): H[k] = v
    for m, v in {**(projp or {}), **(pv or {})}.items(): H[f'PV2_{m}'] = v
    prj = WCS(H)
    pts = [(1, 1), (w, 1), (1, h), (w, h), (w / 2, h / 3), (0.37 * w, 0.81 * h), (1024.5, 2100.25)]
    world = []
    for x, y in pts:
        u, v = x - hdr['CRPIX1'], y - hdr['CRPIX2']
        xi = hdr['CD1_1'] * u + hdr['CD1_2'] * v
        eta = hdr['CD2_1'] * u + hdr['CD2_2'] * v
        xc, yc = xi + surface(lng, xi, eta), eta + surface(lat, xi, eta)
        world.append([float(c) for c in prj.wcs.p2s([[xc, yc]], 1)['world'][0]])
    split = any(p.endswith(' ') for k, p in hdr.items() if k.startswith('WAT'))
    cases.append({'name': name, 'header': hdr, 'pix': pts, 'native': world, 'pieceEndsWithSpace': split})

# NOAO Mosaic-like corrections: degrees, over ±0.3° of the field.
r = [-0.08, 0.08, -0.16, 0.16]
add('tnx-legendre-half', 'TNX', 'TAN', [2, 4, 4, 2] + r + [1.1e-5, 2.3e-4, -1.9e-4, 3.1e-5, 1.2e-4, -2.2e-5, 4.1e-5, 1.5e-5, -9.0e-6, 2.7e-6],
    [2, 4, 4, 2] + r + [-2.1e-5, -1.4e-4, 2.6e-4, -4.0e-5, 1.0e-5, 1.3e-4, -3.3e-5, 2.2e-5, 6.0e-6, -1.1e-5])
add('tnx-chebyshev-full', 'TNX', 'TAN', [1, 3, 3, 1] + r + [3e-6, 1.1e-4, -7e-5, 2.0e-4, 4e-5, -2e-5, -9e-5, 1.4e-5, 2e-6],
    [1, 3, 3, 1] + r + [-5e-6, 7e-5, 1.3e-4, -4e-5, 9e-5, 3e-5, 2e-6, -6e-6, 1.1e-5])
add('tnx-polynomial-none', 'TNX', 'TAN', [3, 4, 3, 0, -1, 1, -1, 1, 2e-6, 0.011, -0.035, 0.42, -0.009, 0.051],
    [3, 3, 4, 0, -1, 1, -1, 1, -4e-6, 0.008, 0.019, 0.025, 0.37, -0.04])
add('zpx', 'ZPX', 'ZPN', [2, 3, 3, 2] + r + [2e-6, 1.2e-4, -8e-5, 3e-5, 5e-5, -2e-5],
    [2, 3, 3, 2] + r + [-3e-6, -6e-5, 1.1e-4, 4e-5, -1e-5, 7e-5], projp={1: 1.0, 3: 220.0})
assert any(c['pieceEndsWithSpace'] for c in cases), 'no WAT piece ends with a space: the padding is not exercised'
open(sys.argv[1], 'w').write(json.dumps({'generator': 'numpy surfaces + astropy ' + __import__('astropy').__version__, 'cases': cases}, indent=1) + '\n')
print(len(cases), 'IRAF cases')
