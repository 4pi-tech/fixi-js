// Raw colour frames (spec 10): CFA reported, bilinear / superpixel
// debayering through Fixi.readImage and the JS9 adapter.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const { BAYER_W, BAYER_H, bayerPlanes, makeBayerFITS } = require("./helpers/fits-builders");

function plane(data, c, n) {
  return data.subarray(c * n, (c + 1) * n);
}

function adapterLoad(Fixi, adapter, bytes, options) {
  return new Promise((resolve, reject) => {
    adapter.options.error = reject;
    adapter.handleFITSFile(new Uint8Array(bytes), options || {}, (hdu) => resolve(hdu));
  });
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir, fitsCompliance: "strict" });

  const bytes = fs.readFileSync(path.join(__dirname, "data", "fits", "bayer-rggb.fits"));
  assert.ok(
    Buffer.compare(bytes, makeBayerFITS()) === 0,
    "bayer-rggb.fits is stale: run node test/data/scripts/make-bayer-fixture.js"
  );

  // Raw: the mosaic, with its CFA.
  const raw = await Fixi.readImage(bytes, 0, { baseURL: distDir });
  assert.deepEqual(raw.shape, [BAYER_W, BAYER_H]);
  assert.equal(raw.color, undefined);
  assert.deepEqual(raw.cfa, {
    pattern: "RGGB",
    effective: "RGGB",
    xOffset: 0,
    yOffset: 0,
    rowOrder: "BOTTOM-UP",
    source: "header"
  });

  // Bilinear: three full-resolution planes, exact away from the borders.
  const bil = await Fixi.readImage(bytes, 0, { baseURL: distDir, debayer: "bilinear" });
  assert.equal(bil.color, "rgb");
  assert.deepEqual(bil.shape, [BAYER_W, BAYER_H, 3]);
  assert.equal(bil.naxis, 3);
  assert.equal(bil.data.length, BAYER_W * BAYER_H * 3);
  assert.equal(bil.header.NAXIS3, 3);
  assert.equal(bil.header.CTYPE3, "RGB");
  assert.equal(bil.header.FIXI_DEBAYER, "BILINEAR");
  assert.equal(bil.header.BAYERPAT, undefined);
  const n = BAYER_W * BAYER_H;
  for (let c = 0; c < 3; c += 1) {
    const p = plane(bil.data, c, n);
    for (let y = 1; y < BAYER_H - 1; y += 1) {
      for (let x = 1; x < BAYER_W - 1; x += 1) {
        assert.equal(p[y * BAYER_W + x], bayerPlanes(x, y)[c], `plane ${c} at (${x}, ${y})`);
      }
    }
  }

  // Superpixel: half resolution, R and B as stored, G the mean of the greens,
  // WCS rescaled to the 2 x 2 cells.
  const sp = await Fixi.readImage(bytes, 0, { baseURL: distDir, debayer: "superpixel", output: "f64" });
  assert.equal(sp.dtype, "float64");
  assert.deepEqual(sp.shape, [BAYER_W / 2, BAYER_H / 2, 3]);
  const m = (BAYER_W / 2) * (BAYER_H / 2);
  const [x, y] = [5, 7];
  const at = (c) => plane(sp.data, c, m)[y * (BAYER_W / 2) + x];
  assert.equal(at(0), bayerPlanes(2 * x, 2 * y)[0]);
  assert.equal(at(1), (bayerPlanes(2 * x + 1, 2 * y)[1] + bayerPlanes(2 * x, 2 * y + 1)[1]) / 2);
  assert.equal(at(2), bayerPlanes(2 * x + 1, 2 * y + 1)[2]);
  assert.equal(sp.header.CRPIX1, (32 + 0.5) / 2);
  assert.equal(sp.header.CDELT2, 0.001);

  // A wrong header, overridden.
  const over = await Fixi.readImage(bytes, 0, { baseURL: distDir, debayer: "superpixel", cfaPattern: "BGGR" });
  assert.equal(over.cfa.source, "override");
  assert.equal(plane(over.data, 2, m)[0], bayerPlanes(0, 0)[0], "R and B swapped");

  // Frames without CFA ignore the request.
  const plain = makeBayerFITS();
  plain.write("NOTBAYER", plain.indexOf("BAYERPAT"), "ascii");
  const grey = await Fixi.readImage(plain, 0, { baseURL: distDir, debayer: "bilinear" });
  assert.deepEqual(grey.shape, [BAYER_W, BAYER_H]);
  assert.equal(grey.cfa, undefined);

  await assert.rejects(Fixi.readImage(bytes, 0, { baseURL: distDir, debayer: "vng" }), /debayer/);
  await assert.rejects(Fixi.readImage(bytes, 0, { baseURL: distDir, debayer: "bilinear", output: "native" }), /native/);

  // JS9 adapter: bilinear by default, a colour HDU; "none" per load or in the
  // global options keeps the mosaic.
  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, { globalOpts: {} });
  assert.equal(adapter.options.debayer, "bilinear");
  const hdu = await adapterLoad(Fixi, adapter, bytes);
  assert.equal(hdu.color, "rgb");
  assert.equal(hdu.naxis, 3);
  assert.deepEqual(hdu.axis, [0, BAYER_W, BAYER_H, 3]);
  assert.equal(hdu.image.length, n * 3);
  assert.equal(hdu.cfa.pattern, "RGGB");
  assert.ok(hdu.card.some((card) => card.startsWith("BAYERPAT")), "cards stay those of the file");

  const mosaic = await adapterLoad(Fixi, adapter, bytes, { debayer: "none" });
  assert.equal(mosaic.color, undefined);
  assert.equal(mosaic.naxis, 2);
  assert.equal(mosaic.cfa.pattern, "RGGB");

  const half = await adapterLoad(Fixi, adapter, bytes, { debayer: "superpixel" });
  assert.deepEqual(half.axis, [0, BAYER_W / 2, BAYER_H / 2, 3]);

  const quiet = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(quiet, { globalOpts: { debayer: "none" } });
  assert.equal((await adapterLoad(Fixi, quiet, bytes)).naxis, 2);

  console.log("bayer.test.js: ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
