// Unix compress (.Z) input: detected and inflated like gzip and bzip2.
// test/data/compressed/X10320.fits.Z is fits/U10320.fits through macOS
// `compress`; when that command exists, a 2 MB frame is also packed here so
// that the decoder goes through every code size up to 16 bits.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { execFileSync } = require("node:child_process");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const opts = { baseURL: path.join(__dirname, "..", "dist"), fitsCompliance: "strict" };
  await Fixi.init(opts);
  const data = (rel) => new Uint8Array(fs.readFileSync(path.join(__dirname, "data", rel)));

  const plain = data("fits/U10320.fits");
  const packed = data("compressed/X10320.fits.Z");
  assert.deepEqual([packed[0], packed[1]], [0x1f, 0x9d], "compress magic");

  // inspectFITS and readImage read it as the file it was packed from.
  const a = await Fixi.inspectFITS(packed, opts);
  const b = await Fixi.inspectFITS(plain, opts);
  assert.deepEqual(a.hdus.map((h) => [h.kind, h.axes]), b.hdus.map((h) => [h.kind, h.axes]));
  const imgZ = await Fixi.readImage(packed, opts);
  const img = await Fixi.readImage(plain, opts);
  assert.equal(imgZ.width, img.width);
  assert.equal(imgZ.height, img.height);
  assert.deepEqual(Array.from(imgZ.data), Array.from(img.data), "same pixels");

  // Not lazily: Fixi.open says so.
  await assert.rejects(Fixi.open(new Blob([packed]), opts), /compress \(\.Z\)/);

  // A larger frame, packed by the system's compress: 16-bit codes and table clears.
  let packedBig = null;
  const big = data("fits/WEO-M57-Ha-raw-crop.fits");
  try {
    packedBig = execFileSync("compress", ["-c"], { input: big, maxBuffer: 64 * 1024 * 1024 });
  } catch (_err) {
    console.log("compress-z: no `compress` command here, large-file check skipped");
  }
  if (packedBig) {
    const summary = await Fixi.inspectFITS(new Uint8Array(packedBig), opts);
    assert.ok(summary.hdus.some((h) => h.kind === "image"), "large .Z: image HDU");
    const out = await Fixi.readImage(new Uint8Array(packedBig), opts);
    const ref = await Fixi.readImage(big, opts);
    assert.equal(out.data.length, ref.data.length);
    for (let i = 0; i < ref.data.length; i += 997) {
      assert.equal(out.data[i], ref.data[i], `large .Z: pixel ${i}`);
    }
  }

  console.log("compress (.Z) tests passed" + (packedBig ? ` (${big.length} bytes packed to ${packedBig.length})` : ""));
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
