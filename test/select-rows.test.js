// Rows of a table selected and sorted (spec 14), through Fixi.selectRows
// and a lazy document, on test/data/tables/events.fits (5000 events).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const opts = { baseURL: path.join(__dirname, "..", "dist") };
  await Fixi.init(opts);
  const bytes = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "tables", "events.fits")));
  const pha = (await Fixi.readColumn(bytes, 1, "PHA")).data;
  const flag = (await Fixi.readColumn(bytes, 1, "FLAG")).data;

  // Everything, in order.
  const all = await Fixi.selectRows(bytes, 1, opts);
  assert.ok(all instanceof Uint32Array);
  assert.equal(all.length, 5000);
  assert.equal(all[4999], 4999);

  // A filter: the rows that pass, in the table's order.
  const rows = await Fixi.selectRows(bytes, 1, { ...opts, filter: "PHA=100:200 && FLAG" });
  const expected = [];
  for (let r = 0; r < 5000; r += 1) if (pha[r] >= 100 && pha[r] <= 200 && flag[r]) expected.push(r);
  assert.deepEqual(Array.from(rows), expected);

  // Sorted, largest first, by field number too; the lazy document agrees.
  const down = await Fixi.selectRows(bytes, 1, { ...opts, filter: "PHA > 300", sort: 4, descending: true });
  for (let i = 1; i < down.length; i += 1) assert.ok(pha[down[i - 1]] >= pha[down[i]]);
  const doc = await Fixi.open(new Blob([bytes]), opts);
  try {
    assert.deepEqual(Array.from(await doc.selectRows(1, { filter: "PHA > 300", sort: "pha", descending: true })), Array.from(down));
  } finally {
    doc.close();
  }

  // Errors that say what is wrong.
  await assert.rejects(Fixi.selectRows(bytes, 1, { ...opts, sort: "STATUS" }), /8 values per row/);
  await assert.rejects(Fixi.selectRows(bytes, 1, { ...opts, filter: "nope > 1" }), /unknown column 'nope'/);
  await assert.rejects(Fixi.selectRows(bytes, 0, opts));

  console.log(`select rows tests passed (${rows.length} filtered, ${down.length} sorted)`);
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
