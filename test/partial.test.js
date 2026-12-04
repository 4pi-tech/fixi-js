// Partial reads (spec 7) through the public API: regions, strides,
// thumbnails, cube planes, and a WCS that stays valid on the sub-image.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const fitCard = (line) => String(line).slice(0, 80).padEnd(80, " ");

// Header map -> 80-column card text for wcs-lite.
function headerText(header) {
  return Object.entries(header)
    .filter(([k]) => !k.includes("__"))
    .map(([k, v]) => fitCard(`${k.padEnd(8, " ")}= ${typeof v === "string" ? `'${v}'` : String(v)}`))
    .concat([fitCard("END")])
    .join("\n");
}

// Linear CD transform from the header numbers: the sub-image header must
// keep it consistent (wcs-lite projects it further; see wcs.test.js).
function world(h, x, y) {
  const dx = x - h.CRPIX1;
  const dy = y - h.CRPIX2;
  return [h.CRVAL1 + h.CD1_1 * dx + h.CD1_2 * dy, h.CRVAL2 + h.CD2_1 * dx + h.CD2_2 * dy];
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = (more) => Object.assign({ baseURL: distDir, fitsCompliance: "strict" }, more);
  await Fixi.init({ baseURL: distDir });

  const cube = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "fits", "cube-5.fits")));
  const cubefz = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "compressed", "tiles", "cube.rice.fits.fz")));

  // 1) Cube planes, uncompressed and tile-compressed: plane k holds
  //    1000 + 100 k + x + 40 y.
  for (const [name, source] of [["cube-5.fits", cube], ["cube.rice.fits.fz", cubefz]]) {
    for (let k = 0; k < 5; k += 1) {
      const plane = await Fixi.readImage(source, null, opts({ output: "native", region: { start: [0, 0, k], end: [null, null, k + 1] } }));
      assert.ok(plane.data instanceof Uint16Array, name);
      assert.deepEqual(plane.shape, [40, 30, 1]);
      for (const [x, y] of [[0, 0], [39, 0], [7, 29], [39, 29]]) {
        assert.equal(plane.data[y * 40 + x], 1000 + 100 * k + x + 40 * y, `${name} plane ${k} (${x}, ${y})`);
      }
      assert.equal(plane.header.NAXIS3, 1);
    }
  }

  // 2) A region with stride equals the slice of the full read.
  const full = await Fixi.readImage(cube, 0, opts());
  const [x0, x1, sx, y0, y1, sy, k] = [5, 37, 3, 2, 29, 4, 2];
  const part = await Fixi.readImage(cube, 0, opts({ region: { start: [x0, y0, k], end: [x1, y1, k + 1] }, stride: [sx, sy] }));
  const [w, h] = [Math.ceil((x1 - x0) / sx), Math.ceil((y1 - y0) / sy)];
  assert.deepEqual(part.shape, [w, h, 1]);
  for (let j = 0; j < h; j += 1) {
    for (let i = 0; i < w; i += 1) {
      const src = (k * 30 + (y0 + j * sy)) * 40 + (x0 + i * sx);
      assert.equal(part.data[j * w + i], full.data[src], `(${i}, ${j})`);
    }
  }
  assert.equal(part.min, part.data.reduce((a, b) => Math.min(a, b)), "min over the region only");

  // 3) The sub-image WCS: pixel -> sky equals the full image's at the
  //    matching pixel, to 1e-9 deg from the header numbers, and through
  //    wcs-lite (which prints 6 decimals).
  const adapter = Fixi.createRustWasmAdapter();
  const wcsFull = adapter.initwcs(headerText(full.header), 0);
  const wcsPart = adapter.initwcs(headerText(part.header), 0);
  adapter.wcsunits(wcsFull, "degrees");
  adapter.wcsunits(wcsPart, "degrees");
  for (const [i, j] of [[1, 1], [w, h], [4, 3]]) {
    const [fx, fy] = [x0 + 1 + (i - 1) * sx, y0 + 1 + (j - 1) * sy]; // 1-based source pixel
    const a = world(part.header, i, j);
    const b = world(full.header, fx, fy);
    assert.ok(Math.abs(a[0] - b[0]) < 1e-9 && Math.abs(a[1] - b[1]) < 1e-9, `WCS at (${i}, ${j}): ${a} vs ${b}`);
    assert.equal(adapter.pix2wcs(wcsPart, i, j), adapter.pix2wcs(wcsFull, fx, fy), `wcs-lite at (${i}, ${j})`);
  }
  assert.equal(part.header.LTV1, (0 - x0 - 1) / sx + 1);
  assert.equal(part.header.LTM1_1, 1 / sx);

  // 4) Thumbnails: same stride on both axes; plane 0 of a cube.
  const raw = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "fits", "WEO-M57-Ha-raw-crop.fits")));
  const thumb = await Fixi.readImage(raw, 0, opts({ thumbnail: 128 }));
  assert.deepEqual(thumb.shape, [128, 128]); // stride 8 on 1024
  const strided = await Fixi.readImage(raw, 0, opts({ stride: [8, 8] }));
  assert.deepEqual(thumb.data, strided.data);
  const cubeThumb = await Fixi.readImage(cubefz, null, opts({ thumbnail: 10, output: "native" }));
  assert.deepEqual(cubeThumb.shape, [10, 8, 1]);
  assert.equal(cubeThumb.data[1], 1004, "plane 0, column 4");

  // 5) Errors: out of bounds, empty, zero stride, thumbnail with region.
  for (const bad of [
    { region: { start: [0, 0], end: [41, 30] } },
    { region: { start: [3, 0], end: [3, 30] } },
    { stride: [0] },
    { thumbnail: 8, stride: [2] }
  ]) {
    await assert.rejects(Fixi.readImage(cube, 0, opts(bad)), (error) => error.code === "invalid_argument", JSON.stringify(bad));
  }

  // 6) The JS9 path does not change.
  const hdu = await Fixi.extractHDU(cube, 0, opts());
  assert.equal(hdu.image.length, 40 * 30 * 5);

  console.log("partial read tests passed");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
