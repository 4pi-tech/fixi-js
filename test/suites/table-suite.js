const { makeSyntheticTableFITS, sumInt32Array } = require("../helpers/fits-builders");

module.exports = async function runTableSuite(ctx) {
  const { assert, Fixi, distDir } = ctx;

  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, {
    fitsCompliance: "strict",
    maxMemory: 64
  });

  const tableBytes = makeSyntheticTableFITS();
  const tableSummary = await Fixi.inspectFITS(tableBytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(tableSummary.hdus.some((hdu) => hdu.kind === "bintable"), "synthetic table should expose BINTABLE HDU");

  const tableHdu = await new Promise((resolve, reject) => {
    adapter.options.error = (message) => reject(new Error(String(message)));
    adapter.handleFITSFile(tableBytes, {}, (hdu) => {
      try {
        assert.equal(hdu.imtab, "table");
        assert.ok(hdu.data instanceof Int32Array, "table binning should return Int32Array");
        assert.equal(hdu.table.xcol, "X");
        assert.equal(hdu.table.ycol, "Y");
        assert.ok(sumInt32Array(hdu.data) > 0, "table binning should accumulate events");
        resolve(hdu);
      } catch (error) {
        reject(error);
      }
    });
  });

  await new Promise((resolve, reject) => {
    adapter.options.error = (message) => reject(new Error(String(message)));
    adapter.getFITSImage(
      tableHdu.fits,
      tableHdu,
      { bin: 2, xdim: 8, ydim: 8, xcen: 4, ycen: 4, filter: "PHA=100:200", columns: "X Y" },
      (hdu) => {
        try {
          assert.equal(hdu.imtab, "table");
          assert.equal(sumInt32Array(hdu.data), 2, "filtered table binning should keep only two rows");
          resolve();
        } catch (error) {
          reject(error);
        }
      }
    );
  });

  assert.throws(() => {
    Fixi.validateHDU({ bitpix: 12, naxis: 2, axis: [0, 1, 1] }, "strict");
  });
};
