// The JSON the WASM core emits must keep the shapes of fixi 0.8, the last
// release with hand-written JSON (spec 6). test/data/snapshots/json-v1.json
// was recorded from that release through its old ABI; the only differences
// allowed are additive fields, listed in stripAdditive().
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const cp = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const zlib = require("node:zlib");

function load(rel) {
  let bytes = fs.readFileSync(path.join(__dirname, "data", rel));
  if (rel.endsWith(".gz")) bytes = zlib.gunzipSync(bytes);
  if (rel.endsWith(".bz2")) bytes = cp.execFileSync("bzip2", ["-d", "-c"], { input: bytes });
  return new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength);
}

function stripWarningHdu(warnings) {
  return warnings.map(({ hdu, ...rest }) => rest);
}

// Fields added since fixi 0.8: summary.warnings, warnings[].hdu,
// (0.13, spec 3) meta.dtype, always "float32" on this path, and (0.16,
// spec 4) header keys of HIERARCH cards ("ESO DET BITS"), which were not
// parsed before. Only keys named by a HIERARCH card are dropped.
// api_version is the binding version and changes by design.
function stripAdditive(json, kind) {
  const out = JSON.parse(JSON.stringify(json));
  if (kind === "summary") {
    delete out.api_version;
    delete out.warnings;
  }
  if (Array.isArray(out.warnings)) out.warnings = stripWarningHdu(out.warnings);
  if (kind === "meta") {
    if (out.dtype !== "float32") throw new Error(`JS9 path returned dtype ${out.dtype}`);
    delete out.dtype;
    for (const card of out.cards || []) {
      if (!card.startsWith("HIERARCH ")) continue;
      const eq = card.indexOf("=");
      if (eq < 0) continue;
      const key = card.slice(9, eq).trim().split(/\s+/).join(" ");
      if (key) delete out.header[key];
    }
  }
  return out;
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });
  const runtime = Fixi._wasm;

  const snapshots = JSON.parse(fs.readFileSync(path.join(__dirname, "data", "snapshots", "json-v1.json"), "utf8"));
  let images = 0;

  for (const [rel, entry] of Object.entries(snapshots)) {
    const bytes = load(rel);
    for (const [mode, expected] of Object.entries(entry.modes)) {
      const where = `${rel} (${mode})`;
      let doc;
      try {
        doc = runtime.openDocument(bytes, mode === "strict");
      } catch (error) {
        assert.ok(expected.summaryError, `${where}: unexpected error ${error.message}`);
        continue;
      }
      try {
        assert.ok(!expected.summaryError, `${where}: expected an error, got a document`);
        const summary = JSON.parse(doc.summaryJson());
        const { api_version, ...expectedSummary } = expected.summary;
        assert.deepEqual(stripAdditive(summary, "summary"), expectedSummary, `${where}: summary`);
        assert.deepEqual(summary.warnings, [], `${where}: summary.warnings`);

        for (const [index, want] of Object.entries(expected.images)) {
          let got;
          try {
            got = doc.readImage(Number(index));
          } catch (error) {
            assert.ok(want.error, `${where} HDU ${index}: unexpected error ${error.message}`);
            continue;
          }
          assert.ok(!want.error, `${where} HDU ${index}: expected an error (${want.error})`);
          assert.deepEqual(stripAdditive(JSON.parse(got.metaJson), "meta"), want.meta, `${where} HDU ${index}: meta`);
          const sha = crypto
            .createHash("sha256")
            .update(new Uint8Array(got.image.buffer, got.image.byteOffset, got.image.byteLength))
            .digest("hex");
          assert.equal(got.image.length, want.pixels.count, `${where} HDU ${index}: pixel count`);
          assert.equal(sha, want.pixels.sha256, `${where} HDU ${index}: pixels`);
          images += 1;
        }
      } finally {
        doc.close();
      }
    }
  }

  console.log(`JSON snapshots match (${Object.keys(snapshots).length} fixtures, ${images} images)`);
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
