# Each projection alone, against WCSLIB's own routines (astropy's Prjprm):
# plane -> native over a grid, native -> plane over random directions, the
# points WCSLIB rejects included. For test/wcs-projections.test.js.
# python test/data/scripts/make-projection-cases.py test/data/wcs/projection-cases.json
import sys
import json, warnings, numpy as np
warnings.simplefilter('ignore')
from astropy.io import fits
from astropy.wcs import WCS
CONFIGS = [
 ('AZP', {}), ('AZP', {2: 2.0, 3: 30.0}), ('SZP', {}), ('SZP', {1: 2.0, 2: 180.0, 3: 60.0}), ('TAN', {}), ('STG', {}), ('SIN', {}), ('SIN', {1: 0.2, 2: -0.3}),
 ('NCP', {}), ('ARC', {}), ('ZPN', {0: 0.05, 1: 0.975, 2: -0.807, 3: 0.337, 4: -0.065, 5: 0.01, 6: 0.003, 7: -0.001}), ('ZPN', {1: 1.0, 3: -0.3}), ('ZEA', {}), ('AIR', {}), ('AIR', {1: 45.0}),
 ('CYP', {}), ('CYP', {1: 1.0, 2: 0.7071}), ('CEA', {}), ('CEA', {1: 0.5}), ('CAR', {}), ('MER', {}), ('SFL', {}), ('PAR', {}), ('MOL', {}), ('AIT', {}),
 ('COP', {1: 45.0}), ('COP', {1: -30.0, 2: 15.0}), ('COE', {1: 45.0, 2: 25.0}), ('COE', {1: -45.0, 2: 25.0}), ('COD', {1: 45.0, 2: 25.0}), ('COD', {1: 60.0}), ('COO', {1: 45.0, 2: 25.0}), ('COO', {1: -40.0, 2: 10.0}),
 ('BON', {1: 45.0}), ('BON', {1: -30.0}), ('PCO', {}), ('TSC', {}), ('CSC', {}), ('QSC', {}), ('HPX', {}), ('HPX', {1: 6, 2: 4}), ('HPX', {1: 3, 2: 2}), ('XPH', {}),
]
out = []
rng = np.random.default_rng(7)
def rd(v):
    v = float(v)
    return round(v, 11) if np.isfinite(v) else None
for code, pv in CONFIGS:
    H = fits.Header(); H['NAXIS'] = 2; H['NAXIS1'] = 10; H['NAXIS2'] = 10
    H['CTYPE1'] = 'RA---' + code; H['CTYPE2'] = 'DEC--' + code
    H['CRPIX1'] = 0.0; H['CRPIX2'] = 0.0; H['CDELT1'] = 1.0; H['CDELT2'] = 1.0
    lat0 = 30.0 if code == 'NCP' else 0.0
    H['CRVAL1'] = 0.0; H['CRVAL2'] = lat0 if code == 'NCP' else (pv.get(1, 0.0) if code in ('COP','COE','COD','COO') else 0.0)
    for m, v in pv.items(): H[f'PV2_{m}'] = v
    w = WCS(H); w.wcs.set()
    prj = w.wcs.cel.prj
    g = np.linspace(-200, 200, 13)
    xs, ys = np.meshgrid(g, g)
    X = np.concatenate([xs.ravel(), rng.uniform(-120, 120, 30)]); Y = np.concatenate([ys.ravel(), rng.uniform(-120, 120, 30)])
    ph, th = prj.prjx2s(X, Y)
    inv = [[rd(x), rd(y), rd(p), rd(t), 0 if np.isfinite(p) and np.isfinite(t) else 1] for x, y, p, t in zip(X, Y, ph, th)]
    P = rng.uniform(-180, 180, 120); T = np.degrees(np.arcsin(rng.uniform(-1, 1, 120)))
    P = np.concatenate([P, [0, 90, -90, 180, 45, 0, 0]]); T = np.concatenate([T, [90, 0, -89.9, 0, 89.9, -90, 0]])
    x2, y2 = prj.prjs2x(P, T)
    fwd = [[rd(p), rd(t), rd(x), rd(y), 0 if np.isfinite(x) and np.isfinite(y) else 1] for p, t, x, y in zip(P, T, x2, y2)]
    out.append({'code': code, 'pv': {str(k): v for k, v in pv.items()}, 'lat0': lat0, 'inverse': inv, 'forward': fwd})
json.dump({'generator': 'astropy ' + __import__('astropy').__version__ + ', WCSLIB ' + __import__('astropy').wcs._wcs.WCSLIB_VERSION, 'configs': out}, open(sys.argv[1], 'w'), separators=(',', ':'))
print(len(out), 'configs')
