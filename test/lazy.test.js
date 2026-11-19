// Lazy documents through the public API (spec 7, part 2): Fixi.open on a
// Blob / reader gives the same results as Fixi.readImage & co. on the whole
// file, while reading only the bytes each call needs.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const file = (rel) => fs.readFileSync(path.join(__dirname, "data", rel));

function sameBits(a, b, what) {
  assert.equal(a.constructor, b.constructor, `${what}: type`);
  const x = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
  const y = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
  assert.equal(x.length, y.length, `${what}: length`);
  assert.ok(x.every((v, i) => v === y[i]), `${what}: pixels differ`);
}

function sameImage(a, b, what) {
  sameBits(a.data, b.data, what);
  for (const k of ["shape", "header", "cards", "scaling", "nanCount", "blankCount", "warnings"]) {
    assert.deepEqual(a[k], b[k], `${what}: ${k}`);
  }
}

// A reader over a buffer that counts what it is asked for.
function counting(bytes) {
  const stats = { bytes: 0, calls: 0 };
  return {
    stats,
    reader: {
      size: bytes.length,
      read: async (s, e) => {
        stats.bytes += e - s;
        stats.calls += 1;
        return new Uint8Array(bytes.subarray(s, e));
      }
    }
  };
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = { baseURL: distDir, fitsCompliance: "strict" };
  await Fixi.init({ baseURL: distDir });

  // 1) Same results as reading the whole file, from a Blob.
  const rels = [
    "fits/U10320.fits",
    "fits/WFPC2ASSNu5780205bx.fits",
    "fits/cube-5.fits",
    "fits/header-conventions.fits",
    "compressed/tiles/int16-blank.rice.fits.fz",
    "compressed/tiles/float.q4.d2.fits.fz",
    "xisf/MasterDark480s2x2.xisf"
  ];
  for (const rel of rels) {
    const bytes = file(rel);
    const doc = await Fixi.open(new Blob([bytes]), opts);
    const whole = new Uint8Array(bytes);
    for (const hdu of doc.hdus) {
      const what = `${rel} HDU ${hdu.index}`;
      assert.deepEqual(await doc.getHeader(hdu.index), await Fixi.getHeader(whole, hdu.index, opts), `${what}: header`);
      if (hdu.kind !== "image" && hdu.kind !== "compressed-image") continue;
      for (const output of ["f32", "native"]) {
        const o = Object.assign({ output }, opts);
        sameImage(await doc.readImage(hdu.index, o), await Fixi.readImage(whole, hdu.index, o), `${what} ${output}`);
      }
      const axes = hdu.kind === "compressed-image" ? hdu.axes : hdu.axes;
      if (axes.length >= 2 && axes[0] > 4 && axes[1] > 4) {
        const region = { start: [1, 2], end: [Math.floor(axes[0] / 2), axes[1] - 1] };
        const o = Object.assign({ region, stride: [2, 3] }, opts);
        sameImage(await doc.readImage(hdu.index, o), await Fixi.readImage(whole, hdu.index, o), `${what} region`);
      }
    }
    doc.close();
  }

  // 2) Tables.
  const events = file("tables/events.fits");
  const tdoc = await Fixi.open(new Blob([events]), opts);
  assert.deepEqual(await tdoc.readTable(1), await Fixi.readTable(new Uint8Array(events), 1, opts));
  const pha = await tdoc.readColumn(1, "PHA", { start: 10, end: 20 });
  const pha2 = await Fixi.readColumn(new Uint8Array(events), 1, "PHA", Object.assign({ start: 10, end: 20 }, opts));
  assert.deepEqual(Array.from(pha.data), Array.from(pha2.data));
  await assert.rejects(tdoc.readTable(0), (e) => e.code === "not_a_table");
  tdoc.close();

  // 3) Only what is needed is read: a 64 x 64 box of a 2 MB image.
  const m57 = file("fits/WEO-M57-Ha-raw-crop.fits");
  const { reader, stats } = counting(m57);
  const doc = await Fixi.open(reader, opts);
  const opened = stats.bytes;
  assert.ok(opened <= 64 * 1024 + 3, `open read ${opened} bytes`);
  stats.bytes = 0;
  const box = await doc.readImage(0, Object.assign({ region: { start: [100, 200], end: [164, 264] } }, opts));
  assert.deepEqual(box.shape, [64, 64]);
  const width = doc.hdus[0].axes[0];
  // The 64 rows (merged into one fetch: they are close together), nothing else.
  const boxBytes = stats.bytes;
  assert.ok(boxBytes <= 64 * width * 2, `64 x 64 box read ${boxBytes} of ${m57.length} bytes`);
  sameImage(box, await Fixi.readImage(new Uint8Array(m57), 0, Object.assign({ region: { start: [100, 200], end: [164, 264] } }, opts)), "M57 box");
  stats.bytes = 0;
  await doc.getHeader(0);
  assert.equal(stats.bytes, 0, "headers are kept: no read");
  doc.close();

  // 4) Errors.
  const gz = file("compressed/V10320.fits.gz");
  await assert.rejects(Fixi.open(new Blob([gz]), opts), /gzip/);
  await assert.rejects(Fixi.open(new Blob([m57.subarray(0, 4000)]), opts), (e) => e.code === "truncated");
  await assert.rejects(Fixi.open("nope", opts), /Blob/);

  console.log(`lazy document tests passed (64 x 64 box: ${boxBytes} bytes; open: ${opened} bytes of ${m57.length})`);
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
