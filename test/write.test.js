// Writing FITS through the public API (spec 8): Fixi.writeFITS from read
// images, flat headers, cards and typed arrays, read back with Fixi.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const read = (rel) => new Uint8Array(fs.readFileSync(path.join(__dirname, "data", rel)));
process.on("unhandledRejection", () => {});

function sameBits(a, b, what) {
  assert.equal(a.constructor, b.constructor, `${what}: type`);
  assert.equal(a.length, b.length, `${what}: length`);
  const x = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
  const y = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
  assert.ok(x.every((v, i) => v === y[i]), `${what}: pixels differ`);
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = { baseURL: distDir, fitsCompliance: "strict" };
  await Fixi.init({ baseURL: distDir });

  // 1) A read image, written back as it is: same pixels, header, WCS.
  for (const rel of ["fits/U10320.fits", "fits/WFPC2ASSNu5780205bx.fits", "fits/blank-i16.fits", "fits/cube-5.fits", "compressed/tiles/int16-blank.rice.fits.fz"]) {
    const bytes = read(rel);
    for (const output of ["native", "f32", "f64"]) {
      const image = await Fixi.readImage(bytes, null, Object.assign({ output }, opts));
      const written = await Fixi.writeFITS([image], opts);
      const again = await Fixi.readImage(written, 0, Object.assign({ output }, opts));
      sameBits(again.data, image.data, `${rel} ${output}`);
      assert.deepEqual(again.shape, image.shape, `${rel} ${output}: shape`);
      for (const [k, v] of Object.entries(image.header)) {
        if (/^(SIMPLE|XTENSION|EXTEND|PCOUNT|GCOUNT|BITPIX|BZERO|BSCALE|BLANK|CHECKSUM|DATASUM|FIXI_ORIG_BITPIX)$/.test(k)) continue;
        assert.deepEqual(again.header[k], v, `${rel} ${output}: ${k}`);
      }
      if (output === "native") assert.deepEqual(again.scaling, image.scaling, `${rel}: scaling`);
    }
  }

  // 2) A region read keeps its sub-image WCS.
  const m57 = read("fits/WEO-M57-Ha-raw-crop.fits");
  const box = await Fixi.readImage(m57, 0, Object.assign({ region: { start: [100, 50], end: [164, 90] } }, opts));
  const boxFile = await Fixi.writeFITS([box], opts);
  const boxBack = await Fixi.readImage(boxFile, 0, opts);
  assert.deepEqual(boxBack.shape, [64, 40]);
  for (const k of ["CRPIX1", "CRPIX2", "LTV1", "LTV2"]) {
    if (k in box.header) assert.equal(boxBack.header[k], box.header[k], k);
  }

  // 3) Empty primary + extensions from typed arrays and flat headers.
  const warnings = [];
  const file = await Fixi.writeFITS(
    [
      { header: { TELESCOP: "ESO-VLT-U1", "ESO DET CHIP NAME": "CCD-44", HISTORY__0: "made by fixi" } },
      { header: { EXTNAME: "U16", BITPIX: -32 }, data: new Uint16Array([0, 1, 65535, 32768, 7, 9]), shape: [3, 2] },
      { header: { EXTNAME: "U64" }, data: new BigUint64Array([0n, 1n, 18446744073709551615n]) },
      {
        header: [{ keyword: "EXTNAME", value: "SCALED" }, { keyword: "GAIN", value: 2, valueType: "real", comment: "e-/ADU" }],
        data: new Float32Array([100, 100.5, NaN, 16483.5]),
        bitpix: 16,
        scaling: { bzero: 100, bscale: 0.5 },
        blank: -32768
      }
    ],
    Object.assign({ warnings }, opts)
  );
  assert.equal(file.length % 2880, 0);
  assert.deepEqual(warnings.map((w) => w.code), ["structural_keyword_replaced"]);
  const primary = await Fixi.getHeader(file, 0, opts);
  const value = (cards, k) => (cards.find((c) => c.keyword === k) || {}).value;
  assert.equal(value(primary, "NAXIS"), 0);
  assert.equal(value(primary, "ESO DET CHIP NAME"), "CCD-44");
  assert.ok(primary.some((c) => c.keyword === "HISTORY" && c.comment === "made by fixi"));
  const u16 = await Fixi.readImage(file, 1, Object.assign({ output: "native" }, opts));
  assert.deepEqual(Array.from(u16.data), [0, 1, 65535, 32768, 7, 9]);
  assert.deepEqual(u16.shape, [3, 2]);
  const u64 = await Fixi.readImage(file, 2, Object.assign({ output: "native" }, opts));
  assert.deepEqual(Array.from(u64.data), [0n, 1n, 18446744073709551615n]);
  assert.equal(value(await Fixi.getHeader(file, 2, opts), "BZERO"), "9223372036854775808");
  const scaled = await Fixi.readImage(file, 3, Object.assign({ output: "f64" }, opts));
  assert.deepEqual(Array.from(scaled.data).slice(0, 2), [100, 100.5]);
  assert.ok(Number.isNaN(scaled.data[2]));
  assert.equal(scaled.data[3], 16483.5);
  const scaledCards = await Fixi.getHeader(file, 3, opts);
  assert.equal(value(scaledCards, "GAIN"), 2);
  assert.equal(scaledCards.find((c) => c.keyword === "GAIN").valueType, "real");
  for (let i = 0; i < 4; i++) {
    const cards = await Fixi.getHeader(file, i, opts);
    assert.ok(cards.some((c) => c.keyword === "CHECKSUM"), `HDU ${i}: CHECKSUM`);
  }

  // 4) Errors.
  await assert.rejects(Fixi.writeFITS([{ data: new Float32Array([NaN]) , bitpix: 16 }], opts), /BLANK/);
  await assert.rejects(Fixi.writeFITS([{ data: new Float32Array([1]) }, {}], opts), /no data/);
  await assert.rejects(Fixi.writeFITS([], opts), /non-empty/);
  await assert.rejects(Fixi.writeFITS([{ data: "nope" }], opts), /typed array/);

  console.log("FITS writing API tests passed");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
