// Each projection of wcs-projections.ts against WCSLIB's own routines
// (test/data/wcs/projection-cases.json, from astropy's Prjprm): plane ->
// native and native -> plane, to 1e-8°, and the same points rejected.
// One known difference: WCSLIB's PCO inverse rejects points on the central
// meridian (x = 0), where its root search divides 0 by 0; they are on the
// projection, and fixi gives them.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const D2R = Math.PI / 180;

/** Angular distance, degrees. */
function separation(p1, t1, p2, t2) {
  const a = [Math.cos(t1 * D2R) * Math.cos(p1 * D2R), Math.cos(t1 * D2R) * Math.sin(p1 * D2R), Math.sin(t1 * D2R)];
  const b = [Math.cos(t2 * D2R) * Math.cos(p2 * D2R), Math.cos(t2 * D2R) * Math.sin(p2 * D2R), Math.sin(t2 * D2R)];
  return 2 * Math.asin(Math.min(1, Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]) / 2)) / D2R;
}

function run() {
  // The projections are internal to fixi: evaluate the built file and take them.
  const source = fs.readFileSync(path.join(__dirname, "..", "dist", "fixi.js"), "utf8");
  const Projections = new Function("module", "globalThis", source + "\nreturn FixiWcsProjections;")({}, {});
  const { configs } = JSON.parse(fs.readFileSync(path.join(__dirname, "data", "wcs", "projection-cases.json"), "utf8"));
  let points = 0;

  for (const c of configs) {
    const label = c.code + JSON.stringify(c.pv);
    const prj = Projections.create(c.code, (m) => c.pv[m], c.lat0);
    assert.ok(prj, `${label}: created`);
    // CSC's forward and inverse are polynomial fits, which WCSLIB evaluates in single precision.
    const tolerance = c.code === "CSC" ? 5e-5 : 1e-8;

    for (const [x, y, phi, theta, stat] of c.inverse) {
      const out = prj.inverse(x, y);
      points += 1;
      if (stat !== 0) {
        const pcoMeridian = c.code === "PCO" && x === 0 && Math.abs(y) <= 90;
        assert.ok(!out || pcoMeridian, `${label} (${x}, ${y}): WCSLIB rejects it, got ${out}`);
        continue;
      }
      assert.ok(out, `${label} (${x}, ${y}): on the projection for WCSLIB`);
      const d = separation(phi, theta, out[0], out[1]);
      assert.ok(d < tolerance, `${label} (${x}, ${y}): ${out} vs ${phi}, ${theta} (${d}°)`);
    }

    for (const [phi, theta, x, y, stat] of c.forward) {
      const out = prj.forward(phi, theta);
      points += 1;
      if (stat !== 0) {
        assert.equal(out, null, `${label} (${phi}, ${theta}): WCSLIB rejects it, got ${out}`);
        continue;
      }
      assert.ok(out, `${label} (${phi}, ${theta}): on the projection for WCSLIB`);
      // Relative far out (STG near its antipode reaches 10⁵°).
      const d = Math.hypot(out[0] - x, out[1] - y) / Math.max(1, Math.hypot(x, y) / 1000);
      assert.ok(d < tolerance, `${label} (${phi}, ${theta}): ${out} vs ${x}, ${y}`);
    }
  }

  // Every code the module lists is a projection it makes.
  for (const code of Projections.CODES) {
    const pv = (m) => (["COP", "COE", "COD", "COO", "BON"].includes(code) && m === 1 ? 45 : code === "ZPN" && m === 1 ? 1 : undefined);
    assert.ok(Projections.create(code, pv, 30), `${code}: created with its required parameters`);
  }

  console.log(`wcs projection tests passed (${configs.length} configurations, ${points} points against WCSLIB)`);
}

run();
