// Decode benchmark (spec 9): synthetic 4096x4096 FITS images, decoded by the
// release WASM build through the document API. Reports the median of
// several runs of the decode alone (the image stays in WASM memory) and of
// decode + copy into a JS Float32Array.
//   node test/bench/decode.bench.js [runs]
const path = require("node:path");

const N = 4096;
const RUNS = Number(process.argv[2]) || 7;

function card(text) {
  return text.padEnd(80, " ");
}
const kv = (k, v) => card(`${k.padEnd(8, " ")}= ${String(v).padStart(20, " ")}`);

function makeFits(bitpix, extra, fill) {
  let header = [kv("SIMPLE", "T"), kv("BITPIX", bitpix), kv("NAXIS", 2), kv("NAXIS1", N), kv("NAXIS2", N)]
    .concat(extra)
    .concat([card("END")])
    .join("");
  header = header.padEnd(Math.ceil(header.length / 2880) * 2880, " ");
  const size = Math.abs(bitpix) / 8;
  const data = Buffer.alloc(Math.ceil((N * N * size) / 2880) * 2880);
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  let x = 0x2545f491;
  for (let i = 0; i < N * N; i += 1) {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    fill(view, i * size, x >>> 0, i);
  }
  return new Uint8Array(Buffer.concat([Buffer.from(header, "latin1"), data]));
}

const CASES = [
  ["BITPIX 16, BZERO 32768", () => makeFits(16, [kv("BZERO", 32768), kv("BSCALE", 1)], (v, o, r) => v.setInt16(o, (r % 4000) - 31000))],
  ["BITPIX 16, BSCALE 0.5", () => makeFits(16, [kv("BZERO", 100), kv("BSCALE", 0.5)], (v, o, r) => v.setInt16(o, (r % 4000) - 2000))],
  ["BITPIX 32", () => makeFits(32, [], (v, o, r) => v.setInt32(o, r - 2147483648))],
  ["BITPIX -32", () => makeFits(-32, [], (v, o, r, i) => v.setFloat32(o, i % 9973 === 0 ? NaN : (r % 100000) / 7))],
  ["BITPIX -64", () => makeFits(-64, [], (v, o, r) => v.setFloat64(o, (r % 100000) / 7))]
];

function median(values) {
  const s = values.slice().sort((a, b) => a - b);
  return s[s.length >> 1];
}

async function run() {
  const Fixi = require("../../dist/fixi.js");
  await Fixi.init({ baseURL: path.join(__dirname, "..", "..", "dist") });
  const runtime = Fixi._wasm;
  console.log(`fixi ${runtime.version()}  ${N}x${N}  median of ${RUNS} runs`);
  for (const [name, make] of CASES) {
    const doc = runtime.openDocument(make(), true);
    const decode = [];
    const total = [];
    for (let k = 0; k < RUNS; k += 1) {
      const t0 = process.hrtime.bigint();
      const img = doc.readImageHandle(0);
      const t1 = process.hrtime.bigint();
      img.copyData();
      const t2 = process.hrtime.bigint();
      img.free();
      decode.push(Number(t1 - t0) / 1e6);
      total.push(Number(t2 - t0) / 1e6);
    }
    doc.close();
    console.log(`${name.padEnd(24)} decode ${median(decode).toFixed(1).padStart(7)} ms   decode+copy ${median(total).toFixed(1).padStart(7)} ms`);
  }
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
