// Native pixel types and f64 output (spec 3), through the public API:
// Fixi.readImage(source, hdu, { output }).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const card = (text) => text.padEnd(80, " ");
const kv = (k, v) => card(`${k.padEnd(8, " ")}= ${String(v).padStart(20, " ")}`);

function fits(bitpix, extra, write, n) {
  let header = [kv("SIMPLE", "T"), kv("BITPIX", bitpix), kv("NAXIS", 2), kv("NAXIS1", n), kv("NAXIS2", 1)]
    .concat(extra)
    .concat([card("END")])
    .join("");
  header = header.padEnd(Math.ceil(header.length / 2880) * 2880, " ");
  const data = Buffer.alloc(Math.ceil((n * Math.abs(bitpix)) / 8 / 2880) * 2880);
  write(new DataView(data.buffer, data.byteOffset, data.byteLength));
  return new Uint8Array(Buffer.concat([Buffer.from(header, "latin1"), data]));
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = (output) => ({ baseURL: distDir, fitsCompliance: "strict", output });
  await Fixi.init({ baseURL: distDir });

  // 1) Every BITPIX: typed array class and length per output type.
  const cases = [
    { bitpix: 8, extra: [], write: (v) => [0, 255, 7].forEach((x, i) => v.setUint8(i, x)), native: Uint8Array, values: [0, 255, 7] },
    { bitpix: 8, extra: [kv("BZERO", -128)], write: (v) => [0, 128, 255].forEach((x, i) => v.setUint8(i, x)), native: Int8Array, values: [-128, 0, 127] },
    { bitpix: 16, extra: [], write: (v) => [-32768, 0, 32767].forEach((x, i) => v.setInt16(i * 2, x)), native: Int16Array, values: [-32768, 0, 32767] },
    { bitpix: 16, extra: [kv("BZERO", 32768)], write: (v) => [-32768, 0, 32767].forEach((x, i) => v.setInt16(i * 2, x)), native: Uint16Array, values: [0, 32768, 65535] },
    { bitpix: 32, extra: [], write: (v) => [2147483647, -1, 16777217].forEach((x, i) => v.setInt32(i * 4, x)), native: Int32Array, values: [2147483647, -1, 16777217] },
    { bitpix: 32, extra: [kv("BZERO", 2147483648)], write: (v) => [-2147483648, 0, 2147483647].forEach((x, i) => v.setInt32(i * 4, x)), native: Uint32Array, values: [0, 2147483648, 4294967295] },
    { bitpix: -32, extra: [], write: (v) => [1.5, -0, 3.25].forEach((x, i) => v.setFloat32(i * 4, x)), native: Float32Array, values: [1.5, -0, 3.25] },
    { bitpix: -64, extra: [], write: (v) => [0.1 + 1e-15, -2, 1e300].forEach((x, i) => v.setFloat64(i * 8, x)), native: Float64Array, values: [0.1 + 1e-15, -2, 1e300] }
  ];
  for (const c of cases) {
    const bytes = fits(c.bitpix, c.extra, c.write, 3);
    const what = `BITPIX ${c.bitpix} ${c.extra.length ? c.extra[0].trim() : ""}`;
    const f32 = await Fixi.readImage(bytes, 0, opts());
    assert.ok(f32.data instanceof Float32Array, `${what}: default f32`);
    assert.equal(f32.dtype, "float32");
    const f64 = await Fixi.readImage(bytes, 0, opts("f64"));
    assert.ok(f64.data instanceof Float64Array, `${what}: f64`);
    assert.equal(f64.bitpix, -64);
    assert.equal(f64.header.BZERO, undefined, `${what}: BZERO applied, removed`);
    const native = await Fixi.readImage(bytes, 0, opts("native"));
    assert.ok(native.data instanceof c.native, `${what}: ${native.data.constructor.name}`);
    assert.equal(native.data.length, 3);
    assert.equal(native.bitpix, c.bitpix);
    assert.equal(native.scaling, null, `${what}: nothing left to apply`);
    if (c.bitpix > -64) {
      assert.deepEqual(Array.from(native.data), c.values, `${what}: native values`);
      assert.deepEqual(Array.from(f64.data), c.values.map((x) => x + 0), `${what}: f64 values`);
    }
  }

  // 2) 64-bit integers: BigInt64Array, and BigUint64Array for BZERO = 2^63.
  const i64 = [9223372036854775807n, -9223372036854775808n, 9007199254740993n];
  const write64 = (v) => i64.forEach((x, i) => v.setBigInt64(i * 8, x));
  const signed = await Fixi.readImage(fits(64, [], write64, 3), 0, opts("native"));
  assert.ok(signed.data instanceof BigInt64Array);
  assert.deepEqual(Array.from(signed.data), i64, "exact 64-bit integers");
  const unsigned = await Fixi.readImage(fits(64, [kv("BZERO", "9223372036854775808")], write64, 3), 0, opts("native"));
  assert.ok(unsigned.data instanceof BigUint64Array);
  assert.deepEqual(Array.from(unsigned.data), [18446744073709551615n, 0n, 9232379236109516801n]);
  // 2^53 + 1 is exact in native output, rounded in f64.
  const f64of64 = await Fixi.readImage(fits(64, [], write64, 3), 0, opts("f64"));
  assert.equal(f64of64.data[2], 9007199254740992);

  // 3) f64 keeps 0.1 + 1e-15, f32 does not.
  const tiny = fits(-64, [], (v) => v.setFloat64(0, 0.1 + 1e-15), 1);
  assert.equal((await Fixi.readImage(tiny, 0, opts("f64"))).data[0], 0.1 + 1e-15);
  assert.notEqual((await Fixi.readImage(tiny, 0, opts())).data[0], 0.1 + 1e-15);

  // 4) Native with scaling left to apply, BLANK in place.
  const scaled = fits(16, [kv("BZERO", 10), kv("BSCALE", 0.5), kv("BLANK", -1)], (v) => [4, -1, 6].forEach((x, i) => v.setInt16(i * 2, x)), 3);
  const n = await Fixi.readImage(scaled, 0, opts("native"));
  assert.deepEqual(Array.from(n.data), [4, -1, 6]);
  assert.deepEqual(n.scaling, { bzero: 10, bscale: 0.5, blank: -1 });
  assert.equal(n.blankCount, 1);
  assert.equal(n.nanCount, 0);
  const w = await Fixi.readImage(scaled, 0, opts("f64"));
  assert.equal(w.data[0], 12);
  assert.ok(Number.isNaN(w.data[1]));

  // 5) Compressed and XISF images, default HDU selection.
  const tiles = path.join(__dirname, "data", "compressed", "tiles");
  const rice = new Uint8Array(fs.readFileSync(path.join(tiles, "int16.rice.fits.fz")));
  const ricenative = await Fixi.readImage(rice, null, opts("native"));
  assert.equal(ricenative.index, 1, "first image HDU behind fpack's empty primary");
  assert.ok(ricenative.data instanceof Uint16Array);
  assert.equal(ricenative.compression.type, "RICE_1");
  const src = await Fixi.readImage(new Uint8Array(fs.readFileSync(path.join(tiles, "src", "int16.fits"))), 0, opts("native"));
  assert.deepEqual(ricenative.data, src.data, "RICE native == uncompressed native");
  const xisf = await Fixi.readImage(new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "xisf", "MasterDark480s2x2.xisf"))), 0, opts("native"));
  // sampleFormat="Float32": native is the samples as stored, f32 output
  // the same values.
  assert.ok(xisf.data instanceof Float32Array, xisf.dtype);
  assert.equal(xisf.bitpix, -32);
  assert.equal(xisf.scaling, null);
  const xisf32 = await Fixi.readImage(new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "xisf", "MasterDark480s2x2.xisf"))), 0, opts());
  assert.deepEqual(xisf.data, xisf32.data);

  // 6) extractHDU (the JS9 path) still gives Float32Array.
  const hdu = await Fixi.extractHDU(scaled, 0, opts());
  assert.ok(hdu.image instanceof Float32Array);

  // 7) Analysis on f64 pixels, and its cost against f32 (spec: < 1.5x).
  const raw = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "fits", "WEO-M57-Ha-raw-crop.fits")));
  const img32 = await Fixi.readImage(raw, 0, opts());
  const img64 = await Fixi.readImage(raw, 0, opts("f64"));
  const [width, height] = img32.shape;
  const time = async (data) => {
    const t = [];
    let result;
    for (let k = 0; k < 5; k += 1) {
      const t0 = process.hrtime.bigint();
      result = await Fixi.computeStarMetrics(data, width, height);
      t.push(Number(process.hrtime.bigint() - t0) / 1e6);
    }
    t.sort((a, b) => a - b);
    return { ms: t[2], result };
  };
  const m32 = await time(img32.data);
  const m64 = await time(img64.data);
  assert.equal(m64.result.count, m32.result.count, "same stars from f64 pixels");
  assert.ok(Math.abs(m64.result.background - m32.result.background) < 0.01);
  assert.ok(m64.ms < 1.5 * m32.ms, `f64 star metrics ${m64.ms.toFixed(0)} ms vs f32 ${m32.ms.toFixed(0)} ms`);
  const z64 = Fixi.createRustWasmAdapter().computeZscale(img64.data, width, height, {});
  assert.ok(Number.isFinite(z64.z1) && z64.z2 > z64.z1);

  console.log(
    `precision tests passed (star metrics on ${width}x${height}: f32 ${m32.ms.toFixed(0)} ms, f64 ${m64.ms.toFixed(0)} ms)`
  );
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
