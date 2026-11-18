const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const { BLANK_I16_INDEXES, makeBlankI16FITS } = require("./helpers/fits-builders");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir, fitsCompliance: "strict" });

  const bytes = fs.readFileSync(path.join(__dirname, "data", "fits", "blank-i16.fits"));
  assert.ok(
    Buffer.compare(bytes, makeBlankI16FITS()) === 0,
    "blank-i16.fits is stale: run node test/data/scripts/make-blank-i16.js"
  );

  const hdu = await Fixi.extractHDU(bytes, 0, { baseURL: distDir, fitsCompliance: "strict" });
  const image = hdu.image;
  assert.equal(image.length, 64 * 64);

  const nanAt = [];
  for (let i = 0; i < image.length; i += 1) {
    if (Number.isNaN(image[i])) nanAt.push(i);
  }
  assert.deepEqual(nanAt, BLANK_I16_INDEXES, "NaN exactly at the BLANK pixels");
  assert.equal(hdu.blankCount, BLANK_I16_INDEXES.length);
  assert.equal(hdu.nanCount, BLANK_I16_INDEXES.length);
  assert.deepEqual(hdu.warnings, []);
  assert.ok(Number.isFinite(hdu.dmin) && Number.isFinite(hdu.dmax), "dmin/dmax finite");
  assert.ok(hdu.dmin >= 1000, `dmin (${hdu.dmin}) ignores BLANK pixels`);
  assert.ok(hdu.dmax > 3500, `dmax (${hdu.dmax}) is the star peak`);

  const adapter = Fixi.createRustWasmAdapter();
  const zscale = adapter.computeZscale(image, 64, 64, {});
  assert.ok(Number.isFinite(zscale.z1) && Number.isFinite(zscale.z2), "zscale finite");
  assert.ok(zscale.z1 >= 1000, `z1 (${zscale.z1}) ignores BLANK pixels`);

  const metrics = await Fixi.computeStarMetrics(image, 64, 64, { maxRadius: 8 });
  assert.equal(metrics.count, 1, "the one star is found");
  assert.equal(metrics.rejectedNaN, 0);
  assert.deepEqual(metrics.warnings, []);
  assert.ok(Math.abs(metrics.stars[0].x - 40.3) < 0.3 && Math.abs(metrics.stars[0].y - 24.6) < 0.3);

  // All-NaN input: empty result with a warning, no error, valid JSON.
  const empty = await Fixi.computeStarMetrics(new Float32Array(32 * 32).fill(NaN), 32, 32);
  assert.equal(empty.count, 0);
  assert.equal(empty.warnings[0].code, "too_few_finite_pixels");

  // Compat mode: a non-integer BLANK is a warning, strict mode an error.
  const bad = Buffer.from(bytes);
  const at = bad.indexOf("BLANK   =");
  bad.write("BLANK   = 'abc'".padEnd(80, " "), at, "latin1");
  await assert.rejects(
    Fixi.extractHDU(bad, 0, { baseURL: distDir, fitsCompliance: "strict" }),
    /BLANK/
  );
  const compat = await Fixi.extractHDU(bad, 0, { baseURL: distDir, fitsCompliance: "compat" });
  assert.equal(compat.blankCount, 0);
  assert.equal(compat.warnings[0].code, "invalid_blank");

  console.log("fixi-js BLANK tests passed");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
