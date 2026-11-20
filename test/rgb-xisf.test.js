// RGB XISF images read whole (combineRgb), through Fixi.readImage and the
// JS9 adapter (default on).
const assert = require("node:assert/strict");
const path = require("node:path");

const { makeRgbXisf } = require("./helpers/fits-builders");

function adapterLoad(adapter, bytes, options) {
  return new Promise((resolve, reject) => {
    adapter.options.error = reject;
    adapter.handleFITSFile(new Uint8Array(bytes), options || {}, (hdu) => resolve(hdu));
  });
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });
  const bytes = makeRgbXisf(6, 4);
  const at = (c, x, y) => 1000 * (c + 1) + x + 10 * y;

  const g = await Fixi.readImage(bytes, 1, { baseURL: distDir });
  assert.deepEqual(g.shape, [6, 4]);
  assert.equal(g.extname, "G");
  assert.equal(g.color, undefined);

  const rgb = await Fixi.readImage(bytes, 1, { baseURL: distDir, combineRgb: true });
  assert.deepEqual(rgb.shape, [6, 4, 3]);
  assert.equal(rgb.color, "rgb");
  assert.equal(rgb.index, 0);
  assert.equal(rgb.header.NAXIS3, 3);
  assert.equal(rgb.header.CTYPE3, "RGB");
  for (let c = 0; c < 3; c += 1) {
    assert.equal(rgb.data[c * 24 + 2 * 6 + 5], at(c, 5, 2), `plane ${c}`);
  }

  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, { globalOpts: {} });
  assert.equal(adapter.options.combineRgb, true);
  const hdu = await adapterLoad(adapter, bytes);
  assert.equal(hdu.color, "rgb");
  assert.deepEqual(hdu.axis, [0, 6, 4, 3]);
  assert.equal(hdu.image.length, 72);
  assert.equal(hdu.image[48], at(2, 0, 0));

  const separate = await adapterLoad(adapter, bytes, { combineRgb: false });
  assert.equal(separate.color, undefined);
  assert.deepEqual(separate.axis, [0, 6, 4]);

  const quiet = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(quiet, { globalOpts: { combineRgb: false } });
  assert.equal((await adapterLoad(quiet, bytes)).naxis, 2);

  console.log("rgb-xisf.test.js: ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
