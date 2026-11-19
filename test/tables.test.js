// Tables through the public API (spec 5): Fixi.readTable / readColumn, the
// filter language's errors, ASCII tables, and no code generation anywhere.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const read = (name) => new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "tables", name)));

// The adapter reports errors to options.error and then also throws inside
// a promise's catch (behaviour since fixi 0.1, see rust-adapter-shared.ts
// reportError): each reported error leaves an unhandled rejection, which
// would end this process. The errors themselves are asserted below.
process.on("unhandledRejection", () => {});

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = (more) => Object.assign({ baseURL: distDir, fitsCompliance: "strict" }, more);
  await Fixi.init({ baseURL: distDir });

  // 1) No `new Function` / `eval` in the shipped bundle (CSP without
  //    'unsafe-eval'; filters from URLs cannot run code).
  const bundle = fs.readFileSync(path.join(distDir, "fixi.js"), "utf8");
  assert.doesNotMatch(bundle, /new\s+Function\s*\(/, "dist/fixi.js must not call new Function");
  assert.doesNotMatch(bundle, /(^|[^\w.$])eval\s*\(/m, "dist/fixi.js must not call eval");

  // 2) Layout.
  const columns = read("columns.fits");
  const table = await Fixi.readTable(columns, 1, opts());
  assert.equal(table.kind, "binary");
  assert.equal(table.nrows, 30);
  assert.deepEqual(table.columns.map((c) => c.name).slice(0, 4), ["FLAG", "BITS", "BYTE", "USHORT"]);
  const matrix = table.columns.find((c) => c.name === "MATRIX");
  assert.deepEqual(matrix.dims, [3, 2]);
  const scaled = table.columns.find((c) => c.name === "SCALED");
  assert.deepEqual([scaled.tscal, scaled.tzero, scaled.tnull], [0.5, 10, "-999"]);

  // 3) Typed columns.
  const col = (name, more) => Fixi.readColumn(columns, 1, name, opts(more));
  const ushort = await col("ushort");
  assert.ok(ushort.data instanceof Uint16Array, "TZERO 32768 -> Uint16Array");
  assert.deepEqual(Array.from(ushort.data.slice(0, 3)), [0, 2000, 4000]);
  const raw = await col("USHORT", { scaling: false });
  assert.ok(raw.data instanceof Int16Array);
  const big = await col("BIG");
  assert.ok(big.data instanceof BigInt64Array);
  assert.equal(big.data[1], 9007199254740994n, "64-bit integers exact");
  const sc = await col("SCALED");
  assert.ok(sc.data instanceof Float64Array);
  assert.ok(Number.isNaN(sc.data[0]), "TNULL -> NaN");
  const cpx = await col("CPX", { start: 6, end: 7 });
  assert.ok(cpx.data instanceof Float32Array);
  assert.deepEqual(Array.from(cpx.data), [6, -3], "complex as interleaved pairs");
  const text = await col("TEXT", { start: 0, end: 4 });
  assert.deepEqual(text.data, ["ab", "cd e", "", "xyz!"]);
  const flag = await col("FLAG", { end: 3 });
  assert.deepEqual(flag.data, [true, false, null]);
  const varj = await col("VARJ", { start: 3, end: 4 });
  assert.equal(varj.dtype, "varlen");
  assert.deepEqual(varj.data, [[300, 301, 302]]);
  const byIndex = await Fixi.readColumn(columns, 1, 3, opts({ start: 10, end: 12 }));
  assert.deepEqual(Array.from(byIndex.data), [90, 99]);

  // 4) ASCII tables.
  const ascii = await Fixi.readTable(read("ascii.fits"), 1, opts());
  assert.equal(ascii.kind, "ascii");
  const count = await Fixi.readColumn(read("ascii.fits"), 1, "COUNT", opts({ end: 2 }));
  assert.ok(Number.isNaN(count.data[0]) && count.data[1] === -23);

  // 5) Errors: unknown column, bad rows, not a table, bad filters.
  await assert.rejects(col("NOPE"), /no column named NOPE/);
  await assert.rejects(col("BYTE", { start: 5, end: 99 }), /outside/);
  await assert.rejects(Fixi.readTable(columns, 0, opts()), (e) => e.code === "not_a_table");
  const events = read("events.fits");
  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, { fitsCompliance: "strict" });
  const bin = (filter) =>
    new Promise((resolve, reject) => {
      adapter.options.error = (message) => reject(new Error(String(message)));
      adapter.handleFITSFile(events, { filter, bin: 16 }, resolve);
    });
  for (const [filter, message] of [
    ["bogus > 1", /unknown column 'bogus'/],
    ["pha >", /unexpected end/],
    ["[][(![]+[])[+[]]]", /invalid filter/],
    ["this.constructor('return process')()", /invalid filter/],
    ["(".repeat(500) + "pha" + ")".repeat(500), /nested/]
  ]) {
    await assert.rejects(bin(filter), message, filter.slice(0, 40));
  }
  // A single = is equality now (the TypeScript rejected it).
  const eq = await bin("ccd_id = 7");
  const eq2 = await bin("ccd_id == 7");
  assert.deepEqual(Array.from(eq.data), Array.from(eq2.data));

  console.log("table API tests passed");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
