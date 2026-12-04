// wcs-lite against astropy (WCSLIB): pixel -> sky for every projection
// (with PV parameters, a moved reference point, LONPOLE / LATPOLE), SIP,
// TPV, PC / CROTA2, swapped axes, a pole in the field; sky -> pixel round
// trips; conversions between ICRS / FK5 / galactic / ecliptic; IRAF's TNX
// and ZPX; and the headers that must get no WCS rather than wrong
// coordinates. Reference values: test/data/wcs/astropy-cases.json and
// iraf-cases.json. Each projection alone is also checked against WCSLIB's
// own routines, point by point, by test/wcs-projections.test.js.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const fitCard = (line) => String(line).slice(0, 80).padEnd(80, " ");

function headerText(header) {
  return Object.entries(header)
    .map(([k, v]) => {
      const value = typeof v === "string" ? `'${v}'` : typeof v === "boolean" ? (v ? "T" : "F") : String(v);
      return fitCard(`${k.padEnd(8, " ")}= ${value}`);
    })
    .concat([fitCard("END")])
    .join("\n");
}

/** Angular distance, arcseconds. */
function separation([a1, d1], [a2, d2]) {
  const r = Math.PI / 180;
  const s = Math.sin(d1 * r) * Math.sin(d2 * r) + Math.cos(d1 * r) * Math.cos(d2 * r) * Math.cos((a1 - a2) * r);
  return Math.acos(Math.min(1, Math.max(-1, s))) / r * 3600;
}

function parse(text) {
  const [a, b, sys] = String(text).trim().split(/\s+/);
  return { lon: Number(a), lat: Number(b), sys };
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  await Fixi.init({ baseURL: path.join(__dirname, "..", "dist") });
  const adapter = Fixi.createRustWasmAdapter();
  const { cases, refused } = JSON.parse(fs.readFileSync(path.join(__dirname, "data", "wcs", "astropy-cases.json"), "utf8"));

  for (const c of cases) {
    const wcs = adapter.initwcs(headerText(c.header), 0);
    assert.ok(wcs > 0, `${c.name}: initwcs`);
    adapter.wcsunits(wcs, "degrees");
    const native = adapter.wcssys(wcs);

    c.pix.forEach(([x, y], i) => {
      const ref = c.native[i];
      const out = adapter.pix2wcs(wcs, x, y);
      if (!Number.isFinite(ref[0])) {
        assert.equal(out, "", `${c.name} (${x}, ${y}): off the projection`);
        return;
      }
      const got = parse(out);
      // pix2wcs prints 6 decimals (0.0036″ on latitude).
      assert.ok(separation([got.lon, got.lat], ref) < 0.01, `${c.name} (${x}, ${y}): ${out} vs ${ref}`);
      // Back to pixels from the exact sky position.
      const back = adapter.wcs2pix(wcs, ref[0], ref[1]).trim().split(/\s+/).map(Number);
      // AP / BP, and CSC's inverse (a polynomial fit, as in WCSLIB), are approximate.
      const tolerance = c.header.AP_ORDER ? 0.05 : /CSC/.test(c.header.CTYPE1) ? 0.01 : 1e-4;
      assert.ok(Math.hypot(back[0] - x, back[1] - y) < tolerance, `${c.name} (${x}, ${y}) round trip: ${back}`);
    });

    // Other systems, as astropy converts them (ICRS = FK5 J2000 to 0.02″;
    // ecliptic obliquity IAU 1976 vs 2006: 0.04″): 0.1″, on the sky and in pixels.
    const info = JSON.parse(adapter.wcsinfo(wcs));
    const arcsecPerPixel = Math.min(info.cdelt1, info.cdelt2) * 3600;
    for (const [system, refs] of Object.entries(c.systems)) {
      assert.equal(adapter.wcssys(wcs, system), system, `${c.name}: switch to ${system}`);
      c.pix.forEach(([x, y], i) => {
        if (!Number.isFinite(c.native[i][0])) {
          return; // off the projection
        }
        const got = parse(adapter.pix2wcs(wcs, x, y));
        assert.equal(got.sys, system, `${c.name} in ${system} (${x}, ${y})`);
        assert.ok(separation([got.lon, got.lat], refs[i]) < 0.1, `${c.name} in ${system} (${x}, ${y}): ${got.lon} ${got.lat} vs ${refs[i]}`);
        const back = adapter.wcs2pix(wcs, refs[i][0], refs[i][1]).trim().split(/\s+/).map(Number);
        assert.ok(Math.hypot(back[0] - x, back[1] - y) * arcsecPerPixel < 0.1, `${c.name} from ${system} (${x}, ${y}): ${back}`);
      });
      adapter.wcssys(wcs, native);
    }
    adapter.freewcs(wcs);
  }

  // IRAF's TNX and ZPX, against an independent evaluation (iraf-cases.json):
  // WCSLIB and AST do not apply them, so that is the reference.
  const iraf = JSON.parse(fs.readFileSync(path.join(__dirname, "data", "wcs", "iraf-cases.json"), "utf8")).cases;
  for (const c of iraf) {
    const wcs = adapter.initwcs(headerText(c.header), 0);
    assert.ok(wcs > 0, `${c.name}: initwcs`);
    adapter.wcsunits(wcs, "degrees");
    assert.equal(JSON.parse(adapter.wcsinfo(wcs)).ptype, c.header.CTYPE1.slice(5, 8));
    c.pix.forEach(([x, y], i) => {
      const got = parse(adapter.pix2wcs(wcs, x, y));
      assert.ok(separation([got.lon, got.lat], c.native[i]) < 0.01, `${c.name} (${x}, ${y}): ${got.lon} ${got.lat} vs ${c.native[i]}`);
      const back = adapter.wcs2pix(wcs, c.native[i][0], c.native[i][1]).trim().split(/\s+/).map(Number);
      assert.ok(Math.hypot(back[0] - x, back[1] - y) < 1e-4, `${c.name} (${x}, ${y}) round trip: ${back}`);
    });
    adapter.freewcs(wcs);
  }
  // Without its corrections a TNX header is plain TAN; with unreadable ones, no WCS.
  const tnx = { ...iraf[0].header };
  for (const k of Object.keys(tnx)) {
    if (/^WAT[12]_/.test(k)) delete tnx[k];
  }
  assert.ok(adapter.initwcs(headerText(tnx), 0) > 0, "TNX without lngcor / latcor");
  assert.equal(adapter.initwcs(headerText({ ...tnx, WAT1_001: 'wtype=tnx axtype=ra lngcor = "2. 4. 4. 2. 0 0 0 0 1"' }), 0), 0, "TNX with a broken surface");

  // Native systems from the header.
  const sysOf = (name) => {
    const c = cases.find((k) => k.name === name);
    const wcs = adapter.initwcs(headerText(c.header), 0);
    return adapter.wcssys(wcs);
  };
  assert.equal(sysOf("tan-sip"), "ICRS");
  assert.equal(sysOf("tan-wide-pc"), "FK5");
  assert.equal(sysOf("tan-crota-pole"), "ICRS", "neither RADESYS nor EQUINOX: ICRS");
  assert.equal(sysOf("zea-galactic"), "galactic");

  // FK4 stays FK4: no exact conversion here, so none is offered.
  const fk4 = adapter.initwcs(headerText({ CTYPE1: "RA---TAN", CTYPE2: "DEC--TAN", CRPIX1: 1, CRPIX2: 1, CRVAL1: 10, CRVAL2: 20, CDELT1: -1e-3, CDELT2: 1e-3, RADESYS: "FK4", EQUINOX: 1950.0 }), 0);
  assert.equal(adapter.wcssys(fk4), "FK4");
  assert.equal(adapter.wcssys(fk4, "galactic"), "FK4", "FK4 -> galactic refused");
  assert.match(adapter.pix2wcs(fk4, 1, 1), /FK4$/);

  // Sexagesimal output (the default for equatorial systems).
  const sexa = adapter.initwcs(headerText(cases[0].header), 0);
  assert.equal(adapter.wcsunits(sexa), "sexagesimal");
  assert.match(adapter.pix2wcs(sexa, 1000.5, 750.5), /^05:35:16\.800 -05:23:24\.000 ICRS$/);

  // The far side of a TAN projection.
  const tan = adapter.initwcs(headerText(cases[0].header), 0);
  assert.equal(adapter.wcs2pix(tan, 83.82 + 180, 5.39), "", "antipode of the tangent point");

  // Linear (not celestial) axes keep the linear transform.
  const linear = adapter.initwcs(headerText({ CTYPE1: "LINEAR", CTYPE2: "LINEAR", CRPIX1: 1, CRPIX2: 1, CRVAL1: 100, CRVAL2: 200, CDELT1: 2, CDELT2: 3 }), 0);
  assert.equal(adapter.wcssys(linear), "linear");
  assert.equal(adapter.pix2wcs(linear, 11, 21), "120.000000 260.000000 linear");
  assert.equal(adapter.wcs2pix(linear, 120, 260), "11.000000 21.000000");

  // No WCS rather than wrong coordinates.
  for (const header of refused) {
    assert.equal(adapter.initwcs(headerText(header), 0), 0, `refused: ${header.CTYPE1} / ${header.CTYPE2}`);
  }

  console.log(`wcs tests passed (${cases.length} astropy cases, ${iraf.length} IRAF cases, ${refused.length} refused headers)`);
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
