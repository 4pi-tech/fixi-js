const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const runAdapterSuite = require("./suites/adapter-suite");
const runInspectCompressionSuite = require("./suites/inspect-compression-suite");
const runTableSuite = require("./suites/table-suite");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");

  const fitsBytes = fs.readFileSync(path.join(__dirname, "data", "fits", "U10320.fits"));
  const gzipBytes = fs.readFileSync(path.join(__dirname, "data", "compressed", "V10320.fits.gz"));
  const bzip2Bytes = fs.readFileSync(path.join(__dirname, "data", "compressed", "W10320.fits.bz2"));

  await Fixi.init({ baseURL: distDir, fitsCompliance: "strict" });

  const ctx = {
    assert,
    bzip2Bytes,
    distDir,
    fitsBytes,
    Fixi,
    gzipBytes
  };

  await runInspectCompressionSuite(ctx);
  await runAdapterSuite(ctx);
  await runTableSuite(ctx);

  console.log("fixi-js tests passed");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
