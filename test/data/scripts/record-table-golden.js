// Records the JS9 table-binning outputs of the TypeScript implementation
// (fixi <= 0.14, before spec 5 moved binning to Rust) into
// test/data/snapshots/tables-v1.json. Kept for provenance: it must be run
// against a dist/ built from 0.14.0 to reproduce the file.
//   node test/data/scripts/record-table-golden.js
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const { TABLE_CASES } = require("../../helpers/table-cases");

async function run() {
  const root = path.join(__dirname, "..", "..", "..");
  // Loaded as a classic script in the global context, as a browser page
  // does: the old filters were compiled with `new Function`, which runs in
  // the global scope and calls FixiFitsTable.* (64-bit and string columns),
  // a namespace only global in that setting.
  globalThis.require = require;
  require("node:vm").runInThisContext(fs.readFileSync(path.join(root, "dist", "fixi.js"), "utf8"), { filename: "fixi.js" });
  const Fixi = globalThis.Fixi;
  await Fixi.init({ baseURL: path.join(root, "dist") });
  const out = {};
  for (const c of TABLE_CASES) {
    const adapter = Fixi.createRustWasmAdapter();
    Fixi.configureForJS9(adapter, { fitsCompliance: "strict" });
    const hdu = await new Promise((resolve, reject) => {
      adapter.options.error = (message) => reject(new Error(String(message)));
      adapter.handleFITSFile(c.bytes(), Object.assign({}, c.options), resolve);
    }).catch((error) => ({ error: String(error.message) }));
    if (hdu.error) {
      out[c.name] = { error: hdu.error };
      continue;
    }
    let sum = 0;
    for (let i = 0; i < hdu.data.length; i += 1) sum += hdu.data[i];
    out[c.name] = {
      sha256: crypto.createHash("sha256").update(Buffer.from(hdu.data.buffer, hdu.data.byteOffset, hdu.data.byteLength)).digest("hex"),
      sum,
      dmin: hdu.dmin,
      dmax: hdu.dmax,
      axis: hdu.axis,
      bitpix: hdu.bitpix,
      naxis: hdu.naxis,
      head: hdu.head,
      card: hdu.card,
      table: hdu.table
    };
  }
  const file = path.join(root, "test", "data", "snapshots", "tables-v1.json");
  fs.writeFileSync(file, JSON.stringify(out, null, 1) + "\n");
  const errors = Object.values(out).filter((v) => v.error).length;
  console.log(`wrote ${file}: ${Object.keys(out).length} cases (${errors} errors)`);
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
