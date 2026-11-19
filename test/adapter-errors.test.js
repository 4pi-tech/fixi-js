// JS9 adapter errors (handleFITSFile / getFITSImage) go to options.error,
// or to console.error without one, and never leave an unhandled promise
// rejection behind (before 0.17.1 every reported error did, which ends a
// Node >= 15 process).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const rejections = [];
process.on("unhandledRejection", (reason) => rejections.push(reason));

const tick = () => new Promise((resolve) => setTimeout(resolve, 20));

async function run() {
  const Fixi = require("../dist/fixi.js");
  await Fixi.init({ baseURL: path.join(__dirname, "..", "dist") });
  const events = new Uint8Array(fs.readFileSync(path.join(__dirname, "data", "tables", "events.fits")));
  const notFits = new Uint8Array(2880).fill(65);

  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, { fitsCompliance: "strict" });

  // 1) With options.error: the message arrives there, once.
  const seen = [];
  adapter.options.error = (message) => seen.push(String(message));
  adapter.handleFITSFile(events, { filter: "bogus > 1" }, () => assert.fail("handler called"));
  adapter.handleFITSFile(notFits, {}, () => assert.fail("handler called"));
  await tick();
  assert.equal(seen.length, 2, JSON.stringify(seen));
  assert.match(seen[0], /unknown column 'bogus'/);

  // 2) Without options.error: console.error, no rejection.
  const logged = [];
  const consoleError = console.error;
  console.error = (...args) => logged.push(args.join(" "));
  try {
    adapter.options.error = undefined;
    adapter.handleFITSFile(notFits, {}, () => assert.fail("handler called"));
    await tick();
    // 3) An options.error that throws is reported, not rethrown.
    adapter.options.error = () => {
      throw new Error("callback broke");
    };
    adapter.handleFITSFile(notFits, {}, () => assert.fail("handler called"));
    // A handler that throws is an error too.
    adapter.handleFITSFile(events, {}, () => {
      throw new Error("handler broke");
    });
    await tick();
  } finally {
    console.error = consoleError;
  }
  assert.ok(logged.length >= 3, JSON.stringify(logged));
  assert.ok(logged.some((l) => /fixi:/.test(l)));
  assert.ok(logged.some((l) => /callback broke/.test(l)));

  // 4) getFITSImage without a source: a synchronous throw, as before.
  adapter.options.error = (message) => seen.push(String(message));
  assert.throws(() => adapter.getFITSImage(null, null, {}, () => {}), /unable to resolve FITS source/);

  await tick();
  assert.deepEqual(rejections, [], "unhandled rejections");
  console.log("adapter error tests passed (no unhandled rejection)");
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
