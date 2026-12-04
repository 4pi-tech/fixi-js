// fixi.js in a Web Worker: no document, no process, no require. The core
// must come through fetch (it used to be taken for Node there and fail with
// "Node require() is not available"). The script is evaluated the way a
// worker does it, in a context with only the worker's globals.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

async function run() {
  const distDir = path.join(__dirname, "..", "dist");
  const source = fs.readFileSync(path.join(distDir, "fixi.js"), "utf8");
  const wasmBytes = fs.readFileSync(path.join(distDir, "fixi_core.wasm"));
  const fitsBytes = fs.readFileSync(path.join(__dirname, "data", "fits", "U10320.fits"));

  const requested = [];
  const worker = {
    console,
    fetch: async (url) => {
      requested.push(String(url));
      if (String(url) === "https://example.test/js9/fixi_core.wasm") {
        return new Response(wasmBytes, { headers: { "Content-Type": "application/wasm" } });
      }
      return new Response("not found", { status: 404 });
    },
    Response,
    TextDecoder,
    TextEncoder,
    WebAssembly,
    setTimeout,
    clearTimeout,
    queueMicrotask
  };
  worker.self = worker;
  const context = vm.createContext(worker);
  vm.runInContext(source, context, { filename: "fixi.js" });

  for (const name of ["document", "process", "require", "module"]) {
    assert.equal(vm.runInContext(`typeof ${name}`, context), "undefined", `${name} in the worker`);
  }

  const Fixi = worker.Fixi;
  assert.ok(Fixi, "fixi.js defines Fixi on the worker's global");
  await Fixi.init({ baseURL: "https://example.test/js9/" });
  assert.deepEqual(requested, ["https://example.test/js9/fixi_core.wasm"]);

  const image = await Fixi.readImage(new Uint8Array(fitsBytes));
  assert.ok(image.shape.length >= 2, "the image is read through the fetched core");
  assert.ok(image.data.length > 0, "the image has pixels");

  console.log("worker.test.js: ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
