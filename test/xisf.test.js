const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const xisfPath = path.join(__dirname, "data", "xisf", "MasterDark480s2x2.xisf");

  if (!fs.existsSync(xisfPath)) {
    console.log("xisf fixture missing, skipping XISF test");
    return;
  }

  const xisfBytes = fs.readFileSync(xisfPath);

  await Fixi.init({ baseURL: distDir, fitsCompliance: "strict" });

  const summary = await Fixi.inspectFITS(xisfBytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(Array.isArray(summary.hdus), "summary.hdus should be an array");
  assert.ok(summary.hdus.length >= 1, "expected at least one XISF image");

  const first = summary.hdus[0];
  assert.equal(first.kind, "image", "XISF descriptor should be reported as image");
  assert.ok(Array.isArray(first.axes) && first.axes.length === 2, "XISF axes should be 2D");
  assert.ok(first.axes[0] > 0 && first.axes[1] > 0, "XISF axes should be positive");

  const hdu = await Fixi.extractHDU(xisfBytes, 0, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(hdu, "extractHDU should return an HDU");
  assert.equal(hdu.bitpix, -32, "HDU bitpix should be normalized to -32");
  assert.equal(hdu.naxis, 2, "XISF HDU should be 2D");
  assert.ok(hdu.image instanceof Float32Array || ArrayBuffer.isView(hdu.image), "image should be a typed array");
  assert.equal(hdu.image.length, hdu.axis[1] * hdu.axis[2], "image length should match axis product");
  assert.equal(hdu.blankCount, 0, "XISF never applies BLANK");
  assert.equal(typeof hdu.nanCount, "number", "XISF results carry nanCount");
  assert.deepEqual(hdu.warnings, [], "XISF results carry warnings");

  const head = hdu.head || {};
  assert.equal(head.NAXIS, 2, "head.NAXIS should be 2");
  assert.equal(head.NAXIS1, hdu.axis[1], "head.NAXIS1 should match axis[1]");
  assert.equal(head.NAXIS2, hdu.axis[2], "head.NAXIS2 should match axis[2]");
  assert.equal(head.FIXI_FORMAT, "xisf", "head.FIXI_FORMAT should mark XISF origin");

  let finite = 0;
  for (let i = 0; i < hdu.image.length; i += 1) {
    if (Number.isFinite(hdu.image[i])) {
      finite += 1;
      if (finite > 16) {
        break;
      }
    }
  }
  assert.ok(finite > 0, "expected at least one finite pixel value");

  console.log(
    `xisf fixture: ${hdu.axis[1]}x${hdu.axis[2]} image, dmin=${hdu.dmin}, dmax=${hdu.dmax}`
  );
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
