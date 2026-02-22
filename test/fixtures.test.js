const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");

  const fixtures = [
    {
      rel: "test/data/fits/U10320.fits",
      kind: "fits",
      prefixHex: "53494d504c4520203d"
    },
    {
      rel: "test/data/fits/arc001.fts",
      kind: "fits",
      prefixHex: "53494d504c4520203d"
    },
    {
      rel: "test/data/fits/M31.fits",
      kind: "fits",
      prefixHex: "53494d504c4520203d"
    },
    {
      rel: "test/data/fits/WFPC2ASSNu5780205bx.fits",
      kind: "fits",
      prefixHex: "53494d504c4520203d"
    },
    {
      rel: "test/data/compressed/V10320.fits.gz",
      kind: "gzip",
      prefixHex: "1f8b08"
    },
    {
      rel: "test/data/compressed/W10320.fits.bz2",
      kind: "bzip2",
      prefixHex: "425a68"
    },
    {
      rel: "test/data/xisf/MasterDark480s2x2.xisf",
      kind: "xisf",
      prefixHex: "5849534630313030"
    }
  ];

  await Fixi.init({ baseURL: distDir, fitsCompliance: "strict" });

  for (const fixture of fixtures) {
    const abs = path.join(__dirname, "..", fixture.rel);
    assert.ok(fs.existsSync(abs), `missing fixture: ${fixture.rel}`);

    const stat = fs.statSync(abs);
    assert.ok(stat.size > 0, `empty fixture: ${fixture.rel}`);

    const bytes = fs.readFileSync(abs).subarray(0, 16);
    const got = Buffer.from(bytes).toString("hex").toLowerCase();

    assert.ok(
      got.startsWith(fixture.prefixHex),
      `${fixture.rel} does not match expected ${fixture.kind} signature`
    );
  }

  const fitsFixtures = [
    { name: "U10320.fits", expectImage: true },
    { name: "arc001.fts", expectImage: true },
    { name: "M31.fits", expectImage: false }
  ];

  for (const fixture of fitsFixtures) {
    const abs = path.join(__dirname, "data", "fits", fixture.name);
    const bytes = fs.readFileSync(abs);
    const summary = await Fixi.inspectFITS(bytes, {
      baseURL: distDir,
      fitsCompliance: "strict"
    });

    assert.ok(Array.isArray(summary.hdus), `${fixture.name}: summary.hdus should be an array`);
    assert.ok(summary.hdus.length > 0, `${fixture.name}: expected at least one HDU`);

    if (fixture.expectImage) {
      assert.ok(
        summary.hdus.some((hdu) => hdu.kind === "image"),
        `${fixture.name}: expected an image HDU`
      );
    }
  }

  console.log("fixi-js fixture signatures passed");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
