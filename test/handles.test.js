// Handle-based WASM ABI (spec 6): a file is copied into WASM memory once and
// queried many times; stale handles are errors; memory does not leak.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });
  const runtime = Fixi._wasm;

  const u10320 = fs.readFileSync(path.join(__dirname, "data", "fits", "U10320.fits"));
  const m31 = fs.readFileSync(path.join(__dirname, "data", "fits", "M31.fits"));

  // 1) Double close and use after close are errors, not another object.
  const doc = runtime.openDocument(u10320, true);
  doc.close();
  doc.close(); // no-op on the JS side...
  assert.throws(() => doc.summaryJson(), /after close/);

  const owner = runtime.openDocument(u10320, true);
  const img = owner.readImageHandle(0);
  img.free();
  assert.throws(() => img.copyData(), /after free/);
  owner.close();

  // 2) Errors carry the Rust message and a stable code.
  const m31doc = runtime.openDocument(m31, true);
  assert.throws(() => m31doc.readImage(0), (error) => error.code === "not_an_image" && /HDU 0/.test(error.message));
  assert.throws(() => m31doc.readImage(99), (error) => error.code === "index_out_of_range");
  m31doc.close();
  assert.throws(() => runtime.openDocument(new Uint8Array(100), true), (error) => typeof error.code === "string");

  // 3) Reading N HDUs through the public API copies the file in once.
  const source = new Uint8Array(u10320);
  const before = runtime.stats();
  for (let i = 0; i < 5; i += 1) {
    await Fixi.extractHDU(source, 0, { baseURL: distDir, fitsCompliance: "strict" });
  }
  const after = runtime.stats();
  assert.equal(after.documentsOpened - before.documentsOpened, 1, "one document for five reads");
  assert.equal(after.bytesCopiedIn - before.bytesCopiedIn, source.length, "file copied into WASM once");

  // 4) Analysis on an image read in WASM, without a round trip through JS.
  const doc2 = runtime.openDocument(u10320, true);
  const image = doc2.readImageHandle(0);
  const meta = JSON.parse(image.metaJson());
  const [w, h] = meta.axes;
  const inPlace = image.zscale(w, h, {});
  const viaJs = runtime.computeZscale(image.copyData(), w, h, {});
  assert.deepEqual(inPlace, viaJs, "zscale in place equals zscale on a JS copy");
  image.free();
  doc2.close();

  // 5) 1000 open / read / close cycles: memory stops growing.
  let plateau = 0;
  for (let i = 0; i < 1000; i += 1) {
    const d = runtime.openDocument(u10320, true);
    d.readImage(0);
    d.close();
    const e = runtime.openDocument(m31, true);
    try {
      e.readImage(0);
    } catch (_error) {
      // the error path allocates an error buffer: it must be freed too
    } finally {
      e.close();
    }
    if (i === 50) plateau = runtime.memoryBytes();
  }
  assert.equal(runtime.memoryBytes(), plateau, "WASM memory grew after the first cycles");

  console.log(`handle ABI tests passed (memory ${runtime.memoryBytes()} bytes)`);
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
