# Reference values for fixi's wcs-lite (test/wcs.test.js), computed with astropy (WCSLIB).
# python test/data/scripts/make-wcs-cases.py test/data/wcs/astropy-cases.json (astropy 6 or later)
import json, sys, warnings
import numpy as np
from astropy.io import fits
from astropy.wcs import WCS, FITSFixedWarning
from astropy.coordinates import SkyCoord, FK5, Galactic, BarycentricMeanEcliptic, ICRS
import astropy.units as u
warnings.simplefilter('ignore', FITSFixedWarning)

def hdr(d, w, h):
    H = fits.Header()
    H['NAXIS'] = 2; H['NAXIS1'] = w; H['NAXIS2'] = h
    for k, v in d.items(): H[k] = v
    return H

cases = []
def add(name, d, w, h, systems=()):
    H = hdr(d, w, h)
    wcs = WCS(H)
    pts = [(1, 1), (w, 1), (1, h), (w, h), (w / 2, h / 3), (0.37 * w, 0.81 * h)]
    world = wcs.all_pix2world(np.array(pts, float), 1)
    # (longitude, latitude), whatever the axis order.
    if d['CTYPE1'][:4] in ('DEC-', 'GLAT', 'ELAT'):
        world = world[:, ::-1]
    case = {'name': name, 'header': {k: H[k] for k in H if k not in ('COMMENT', 'HISTORY')}, 'pix': pts, 'native': world.tolist(), 'systems': {}}
    ctype = d['CTYPE1']
    for sysname in systems:
        out = []
        for lon, lat in world:
            if ctype.startswith('GLON'):
                c = SkyCoord(lon * u.deg, lat * u.deg, frame='galactic')
            else:
                rs = d.get('RADESYS', 'ICRS')
                fr = ICRS() if rs == 'ICRS' else FK5(equinox=f"J{d.get('EQUINOX', 2000.0)}")
                c = SkyCoord(lon * u.deg, lat * u.deg, frame=fr)
            t = {'galactic': Galactic(), 'ecliptic': BarycentricMeanEcliptic(equinox='J2000'), 'ICRS': ICRS(), 'FK5': FK5(equinox='J2000')}[sysname]
            cc = c.transform_to(t)
            sph = cc.spherical
            out.append([float(sph.lon.deg), float(sph.lat.deg)])
        case['systems'][sysname] = out
    cases.append(case)

tan_sip = {'CTYPE1': 'RA---TAN-SIP', 'CTYPE2': 'DEC--TAN-SIP', 'CRPIX1': 1000.5, 'CRPIX2': 750.5, 'CRVAL1': 83.82, 'CRVAL2': -5.39,
           'CD1_1': -4.2e-4, 'CD1_2': 2.1e-5, 'CD2_1': 2.0e-5, 'CD2_2': 4.2e-4, 'A_ORDER': 2, 'B_ORDER': 2,
           'A_2_0': 2.1e-6, 'A_1_1': -1.4e-6, 'A_0_2': 8e-7, 'B_2_0': -9e-7, 'B_1_1': 1.7e-6, 'B_0_2': 2.5e-6, 'RADESYS': 'ICRS'}
add('tan-sip', tan_sip, 2000, 1500, ('galactic', 'ecliptic'))
# with inverse polynomials, fitted by astropy
sip_inv = dict(tan_sip)
# simple AP/BP: first-order negatives are a fair inverse at this level
for k in ('A_2_0', 'A_1_1', 'A_0_2'): sip_inv['AP_' + k[2:]] = -tan_sip[k]
for k in ('B_2_0', 'B_1_1', 'B_0_2'): sip_inv['BP_' + k[2:]] = -tan_sip[k]
sip_inv['AP_ORDER'] = 2; sip_inv['BP_ORDER'] = 2
add('tan-sip-inverse', sip_inv, 2000, 1500)
add('tan-wide-pc', {'CTYPE1': 'RA---TAN', 'CTYPE2': 'DEC--TAN', 'CRPIX1': 2048, 'CRPIX2': 2048, 'CRVAL1': 10.68, 'CRVAL2': 41.27,
    'CDELT1': -0.0011, 'CDELT2': 0.0011, 'PC1_1': 0.94, 'PC1_2': -0.34, 'PC2_1': 0.34, 'PC2_2': 0.94, 'RADESYS': 'FK5', 'EQUINOX': 2000.0}, 4096, 4096, ('galactic', 'ICRS'))
add('tan-crota-pole', {'CTYPE1': 'RA---TAN', 'CTYPE2': 'DEC--TAN', 'CRPIX1': 512, 'CRPIX2': 512, 'CRVAL1': 37.95, 'CRVAL2': 89.26,
    'CDELT1': -0.0015, 'CDELT2': 0.0015, 'CROTA2': 25.0}, 1024, 1024)
add('tan-fk5-j2015', {'CTYPE1': 'RA---TAN', 'CTYPE2': 'DEC--TAN', 'CRPIX1': 300, 'CRPIX2': 200, 'CRVAL1': 201.36, 'CRVAL2': -43.02,
    'CD1_1': -2e-4, 'CD1_2': 0, 'CD2_1': 0, 'CD2_2': 2e-4, 'RADESYS': 'FK5', 'EQUINOX': 2015.0}, 600, 400, ('ICRS', 'galactic'))
add('sin', {'CTYPE1': 'RA---SIN', 'CTYPE2': 'DEC--SIN', 'CRPIX1': 400, 'CRPIX2': 300, 'CRVAL1': 201.365, 'CRVAL2': -43.019, 'CDELT1': -0.01, 'CDELT2': 0.01, 'RADESYS': 'FK5', 'EQUINOX': 2000.0}, 800, 600)
add('arc', {'CTYPE1': 'RA---ARC', 'CTYPE2': 'DEC--ARC', 'CRPIX1': 200, 'CRPIX2': 200, 'CRVAL1': 120.0, 'CRVAL2': 60.0, 'CDELT1': -0.05, 'CDELT2': 0.05}, 400, 400)
add('stg', {'CTYPE1': 'RA---STG', 'CTYPE2': 'DEC--STG', 'CRPIX1': 200, 'CRPIX2': 200, 'CRVAL1': 300.0, 'CRVAL2': -70.0, 'CDELT1': -0.1, 'CDELT2': 0.1}, 400, 400)
add('zea-galactic', {'CTYPE1': 'GLON-ZEA', 'CTYPE2': 'GLAT-ZEA', 'CRPIX1': 300, 'CRPIX2': 300, 'CRVAL1': 10.0, 'CRVAL2': 5.0, 'CDELT1': -0.05, 'CDELT2': 0.05}, 600, 600, ('ICRS', 'ecliptic'))
add('car-allsky', {'CTYPE1': 'GLON-CAR', 'CTYPE2': 'GLAT-CAR', 'CRPIX1': 180.5, 'CRPIX2': 90.5, 'CRVAL1': 0.0, 'CRVAL2': 0.0, 'CDELT1': -1.0, 'CDELT2': 1.0}, 360, 180)
add('car-offset', {'CTYPE1': 'RA---CAR', 'CTYPE2': 'DEC--CAR', 'CRPIX1': 100, 'CRPIX2': 100, 'CRVAL1': 150.0, 'CRVAL2': 30.0, 'CDELT1': -0.02, 'CDELT2': 0.02}, 200, 200)
add('cea', {'CTYPE1': 'RA---CEA', 'CTYPE2': 'DEC--CEA', 'CRPIX1': 100, 'CRPIX2': 100, 'CRVAL1': 45.0, 'CRVAL2': 0.0, 'CDELT1': -0.1, 'CDELT2': 0.1, 'PV2_1': 0.8}, 200, 200)
add('mer', {'CTYPE1': 'RA---MER', 'CTYPE2': 'DEC--MER', 'CRPIX1': 100, 'CRPIX2': 100, 'CRVAL1': 45.0, 'CRVAL2': 0.0, 'CDELT1': -0.2, 'CDELT2': 0.2}, 200, 200)
add('sfl', {'CTYPE1': 'RA---SFL', 'CTYPE2': 'DEC--SFL', 'CRPIX1': 100, 'CRPIX2': 100, 'CRVAL1': 45.0, 'CRVAL2': 0.0, 'CDELT1': -0.2, 'CDELT2': 0.2}, 200, 200)
add('ait-allsky', {'CTYPE1': 'GLON-AIT', 'CTYPE2': 'GLAT-AIT', 'CRPIX1': 180.5, 'CRPIX2': 90.5, 'CRVAL1': 0.0, 'CRVAL2': 0.0, 'CDELT1': -0.9, 'CDELT2': 0.9}, 360, 180)
add('swapped-axes', {'CTYPE1': 'DEC--TAN', 'CTYPE2': 'RA---TAN', 'CRPIX1': 50, 'CRPIX2': 60, 'CRVAL1': -20.0, 'CRVAL2': 250.0, 'CDELT1': 0.001, 'CDELT2': -0.001}, 100, 120)
# every other projection, with its PV parameters (paper II), and the distortions WCSLIB reads
def proj(name, code, w, h, cdelt, crval, pv=None, extra=None, systems=()):
    d = {'CTYPE1': 'RA---' + code, 'CTYPE2': 'DEC--' + code, 'CRPIX1': (w + 1) / 2, 'CRPIX2': (h + 1) / 2,
         'CRVAL1': crval[0], 'CRVAL2': crval[1], 'CDELT1': -cdelt, 'CDELT2': cdelt}
    for m, v in (pv or {}).items(): d[f'PV2_{m}'] = v
    d.update(extra or {})
    add(name, d, w, h, systems)
proj('azp', 'AZP', 400, 300, 0.05, (30.0, 40.0), {1: 2.0, 2: 20.0})
proj('szp', 'SZP', 400, 300, 0.05, (210.0, -30.0), {1: 1.5, 2: 160.0, 3: 70.0})
proj('sin-slant', 'SIN', 400, 400, 0.05, (83.6, 22.0), {1: 0.12, 2: -0.2})
proj('ncp', 'NCP', 300, 300, 0.02, (187.7, 12.4))
proj('zpn', 'ZPN', 500, 500, 0.4, (266.4, -28.9), {0: 0.0, 1: 1.0, 2: 0.0, 3: -0.3, 5: 0.05})
proj('air', 'AIR', 400, 400, 0.3, (10.0, 50.0), {1: 45.0})
proj('cyp', 'CYP', 400, 300, 0.4, (100.0, 0.0), {1: 1.0, 2: 0.7071})
proj('par', 'PAR', 400, 200, 0.9, (0.0, 0.0))
proj('mol', 'MOL', 400, 200, 0.9, (0.0, 0.0), systems=('galactic',))
proj('cop', 'COP', 400, 300, 0.2, (150.0, 45.0), {1: 45.0, 2: 15.0})
proj('coe', 'COE', 400, 300, 0.2, (150.0, -45.0), {1: -45.0, 2: 15.0})
proj('cod', 'COD', 400, 300, 0.2, (150.0, 60.0), {1: 60.0, 2: 10.0})
proj('coo', 'COO', 400, 300, 0.2, (150.0, 30.0), {1: 30.0, 2: 20.0})
proj('bon', 'BON', 400, 300, 0.5, (0.0, 0.0), {1: 45.0})
proj('pco', 'PCO', 400, 300, 0.5, (40.0, 0.0))
proj('tsc', 'TSC', 400, 300, 0.6, (0.0, 0.0))
proj('csc', 'CSC', 400, 300, 0.6, (0.0, 0.0))
proj('qsc', 'QSC', 400, 300, 0.6, (0.0, 0.0))
proj('hpx', 'HPX', 400, 200, 0.9, (0.0, 0.0))
proj('hpx-even', 'HPX', 400, 200, 0.9, (0.0, 0.0), {1: 6, 2: 4})
proj('xph', 'XPH', 300, 300, 1.0, (0.0, 90.0))
# a reference point moved off the projection's own (PV1_1, PV1_2), and LONPOLE / LATPOLE
proj('car-ref-point', 'CAR', 300, 200, 0.1, (120.0, 35.0), extra={'PV1_1': 10.0, 'PV1_2': 20.0})
proj('ait-lonpole', 'AIT', 300, 200, 0.6, (45.0, 30.0), extra={'LONPOLE': 30.0, 'LATPOLE': -60.0})
# TPV (SCAMP)
tpv = {'CTYPE1': 'RA---TPV', 'CTYPE2': 'DEC--TPV', 'CRPIX1': 1024.5, 'CRPIX2': 2048.5, 'CRVAL1': 150.1, 'CRVAL2': 2.2,
       'CD1_1': -7.3e-5, 'CD1_2': 1.0e-7, 'CD2_1': -2.0e-7, 'CD2_2': 7.3e-5, 'RADESYS': 'ICRS',
       'PV1_0': 1.2e-4, 'PV1_1': 1.0004, 'PV1_2': -1.1e-4, 'PV1_4': 2.3e-3, 'PV1_5': -1.4e-3, 'PV1_6': 8.0e-4, 'PV1_7': -9.5e-3, 'PV1_9': -8.8e-3, 'PV1_11': 3.0e-3,
       'PV2_0': -9.0e-5, 'PV2_1': 0.9997, 'PV2_2': 2.0e-4, 'PV2_4': -1.9e-3, 'PV2_5': 1.1e-3, 'PV2_6': -5.0e-4, 'PV2_7': -9.1e-3, 'PV2_9': -8.6e-3, 'PV2_10': 1.2e-3}
add('tpv', tpv, 2048, 4096, ('galactic',))
# what must be refused: no WCS rather than wrong coordinates
refused = [
  {'CTYPE1': 'RA---XYZ', 'CTYPE2': 'DEC--XYZ', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1},
  {'CTYPE1': 'RA---TAN-TAB', 'CTYPE2': 'DEC--TAN-TAB', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1},
  {'CTYPE1': 'RA---TAN', 'CTYPE2': 'DEC--SIN', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1},
  {'CTYPE1': 'RA---TAN', 'CTYPE2': 'DEC--TAN', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1},
  {'CTYPE1': 'RA---COP', 'CTYPE2': 'DEC--COP', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1},
  {'CTYPE1': 'RA---CEA', 'CTYPE2': 'DEC--CEA', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1, 'PV2_1': 1.5},
  {'CTYPE1': 'RA---TAN', 'CTYPE2': 'LINEAR', 'CRPIX1': 1, 'CRPIX2': 1, 'CRVAL1': 1, 'CRVAL2': 1, 'CDELT1': -1, 'CDELT2': 1},
]
data = {'generator': 'astropy ' + __import__('astropy').__version__, 'cases': cases, 'refused': refused}
# NaN (off the projection) as null.
open(sys.argv[1], 'w').write(json.dumps(json.loads(json.dumps(data, default=float).replace('NaN', 'null')), indent=1) + '\n')
print(len(cases), 'cases')
