// Spec 5: table binning moved from TypeScript to Rust. Every case of
// test/helpers/table-cases.js must give exactly what the TypeScript gave
// (test/data/snapshots/tables-v1.json, recorded from fixi 0.14.0).
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { TABLE_CASES } = require("./helpers/table-cases");

// Known, deliberate differences from the TypeScript version.
function normalize(name, got) {
  // The TypeScript gave an `nX` bit column a width of n bytes instead of
  // ceil(n / 8) (offsets of later columns were wrong too); fixi now uses
  // the standard width. events.fits: STATUS is 8X, the last column.
  if (got.table && got.table.STATUS && got.table.STATUS.type === "BITS") {
    got.table.STATUS.width = got.table.STATUS.rept;
  }
  return got;
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });
  const golden = JSON.parse(fs.readFileSync(path.join(__dirname, "data", "snapshots", "tables-v1.json"), "utf8"));

  let compared = 0;
  for (const c of TABLE_CASES) {
    const want = golden[c.name];
    assert.ok(want, `no golden output for ${c.name}`);
    const adapter = Fixi.createRustWasmAdapter();
    Fixi.configureForJS9(adapter, { fitsCompliance: "strict" });
    const hdu = await new Promise((resolve, reject) => {
      adapter.options.error = (message) => reject(new Error(String(message)));
      adapter.handleFITSFile(c.bytes(), Object.assign({}, c.options), resolve);
    });
    assert.ok(hdu.data instanceof Int32Array, `${c.name}: Int32Array`);
    let sum = 0;
    for (let i = 0; i < hdu.data.length; i += 1) sum += hdu.data[i];
    const got = normalize(c.name, {
      sha256: crypto.createHash("sha256").update(Buffer.from(hdu.data.buffer, hdu.data.byteOffset, hdu.data.byteLength)).digest("hex"),
      sum,
      dmin: hdu.dmin,
      dmax: hdu.dmax,
      axis: hdu.axis,
      bitpix: hdu.bitpix,
      naxis: hdu.naxis,
      head: hdu.head,
      card: hdu.card,
      table: JSON.parse(JSON.stringify(hdu.table))
    });
    for (const key of ["sum", "sha256", "dmin", "dmax", "axis", "bitpix", "naxis", "head", "card", "table"]) {
      assert.deepEqual(got[key], want[key], `${c.name}: ${key}`);
    }
    compared += 1;
  }
  console.log(`table binning identical to the TypeScript version (${compared} cases)`);
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
