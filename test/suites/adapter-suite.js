const { makeSimpleWcsHeaderText, makeSyntheticImageFITS } = require("../helpers/fits-builders");

module.exports = async function runAdapterSuite(ctx) {
  const { assert, firstImage, Fixi, distDir, fitsBytes } = ctx;

  const adapter = Fixi.createRustWasmAdapter();
  Fixi.configureForJS9(adapter, {
    fitsCompliance: "strict",
    maxMemory: 64
  });

  assert.equal(adapter.capabilities.scaling, true, "adapter should advertise scaling capability");
  assert.equal(adapter.capabilities.wcs, true, "adapter should advertise wcs capability");
  assert.equal(adapter.wcsInitMode, "header", "adapter should request header WCS init mode");

  [
    "initwcs",
    "freewcs",
    "wcsinfo",
    "wcssys",
    "wcsunits",
    "pix2wcs",
    "wcs2pix",
    "reg2wcs",
    "saostrtod",
    "saodtostr",
    "saodtype",
    "vfile",
    "vread",
    "vunlink",
    "vsize",
    "listhdu",
    "vmount",
    "imsection"
  ].forEach((name) => {
    assert.equal(typeof adapter[name], "function", `adapter should expose ${name}()`);
  });

  const wcsHeaderText = makeSimpleWcsHeaderText();
  const wcs = adapter.initwcs(wcsHeaderText, 0);
  assert.ok(wcs > 0, "initwcs should return a positive WCS handle");
  const wcsInfoText = adapter.wcsinfo(wcs);
  assert.equal(typeof wcsInfoText, "string", "wcsinfo should return JSON text");
  const wcsInfo = JSON.parse(wcsInfoText);
  assert.equal(wcsInfo.ptype, "TAN", "wcsinfo should expose TAN projection");
  assert.equal(adapter.wcssys(wcs), "FK5", "default WCS system should be FK5");
  assert.equal(adapter.wcsunits(wcs), "sexagesimal", "default WCS units should be sexagesimal");
  const pixCenter = adapter.wcs2pix(wcs, 180, 45);
  const pixCenterValues = pixCenter.trim().split(/\s+/).map((value) => Number(value));
  assert.ok(Math.abs(pixCenterValues[0] - 50) < 1e-3, "wcs2pix should map CRVAL to CRPIX x");
  assert.ok(Math.abs(pixCenterValues[1] - 50) < 1e-3, "wcs2pix should map CRVAL to CRPIX y");
  const worldCenter = adapter.pix2wcs(wcs, 50, 50);
  assert.ok(worldCenter.includes("FK5"), "pix2wcs should include system suffix");
  assert.equal(adapter.reg2wcs(wcs, "circle(1,2,3)"), "circle(1,2,3)");
  assert.equal(adapter.saostrtod("12:00:00"), 12);
  assert.equal(adapter.saodtype(), ":".charCodeAt(0));
  assert.ok(adapter.saodtostr(12.5, "h", 1).includes("h"));
  adapter.freewcs(wcs);

  const loaded = await new Promise((resolve, reject) => {
    adapter.options.error = (message) => reject(new Error(String(message)));
    adapter.handleFITSFile(
      fitsBytes,
      { extnum: firstImage.index },
      (hdu) => {
        try {
          assert.equal(hdu.bitpix, -32);
          assert.ok(Array.isArray(hdu.axis), "hdu.axis should be present");
          assert.ok(hdu.axis[1] > 0, "axis[1] should be positive");
          assert.ok(hdu.axis[2] > 0, "axis[2] should be positive");
          assert.ok(hdu.data instanceof Float32Array, "decoded data should be Float32Array");
          assert.ok(Number.isFinite(hdu.dmin), "dmin should be finite");
          assert.ok(Number.isFinite(hdu.dmax), "dmax should be finite");
          resolve(hdu);
        } catch (error) {
          reject(error);
        }
      }
    );
  });

  assert.equal(typeof loaded.fits.vfile, "string", "loaded hdu should expose a virtual file name");
  assert.ok(adapter.vsize(loaded.fits.vfile) > 0, "adapter should expose virtual FITS size");
  const listed = adapter.listhdu(loaded.fits.vfile);
  assert.equal(typeof listed, "string", "listhdu should return JSON text");
  const listedHdus = JSON.parse(listed);
  assert.ok(Array.isArray(listedHdus), "listhdu should return an array");
  assert.ok(listedHdus.length > 0, "listhdu should contain at least one HDU entry");
  const binaryRead = adapter.vread(loaded.fits.vfile, "binary");
  assert.ok(binaryRead instanceof Uint8Array, "vread(..., 'binary') should return Uint8Array");

  const textVfile = "fixi_test_runtime.txt";
  adapter.vfile(textVfile, "hello");
  assert.equal(adapter.vread(textVfile), "hello", "vfile/vread should round-trip text payloads");
  assert.equal(adapter.vunlink(textVfile), 1, "vunlink should delete known virtual files");
  assert.equal(adapter.vsize(textVfile), -1, "deleted virtual files should report missing size");

  const source2dVfile = "fixi_test_2d_source.fits";
  const binnedVfile = "fixi_test_binned.fits";
  adapter.vfile(source2dVfile, makeSyntheticImageFITS(8, 6));
  assert.equal(adapter.imsection(source2dVfile, binnedVfile, "0@0,0@0,2", ""), 0, "imsection should succeed");

  const binnedBytes = adapter.vread(binnedVfile, "binary");
  assert.ok(binnedBytes instanceof Uint8Array, "imsection output should be a FITS vfile");
  const binnedSummary = await Fixi.inspectFITS(binnedBytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  const binnedImage = binnedSummary.hdus.find((hdu) => hdu.kind === "image");
  assert.ok(binnedImage, "binned FITS output should contain an image HDU");
  assert.deepEqual(binnedImage.axes, [4, 3], "imsection should downsample both image axes for bin=2");
  adapter.vunlink(source2dVfile);
  adapter.vunlink(binnedVfile);

  await new Promise((resolve, reject) => {
    adapter.options.error = (message) => reject(new Error(String(message)));
    adapter.getFITSImage(loaded.fits, loaded, { extnum: firstImage.index }, (hdu) => {
      try {
        assert.equal(hdu.bitpix, -32);
        assert.ok(hdu.data instanceof Float32Array);
        resolve();
      } catch (error) {
        reject(error);
      }
    });
  });

  const zscale = adapter.computeZscale(
    loaded.data,
    loaded.axis[1],
    loaded.axis[2],
    loaded.bitpix,
    { contrast: 0.25, numsamples: 600, perline: 120 }
  );
  assert.ok(zscale && Number.isFinite(zscale.z1), "computeZscale should return finite z1");
  assert.ok(zscale && Number.isFinite(zscale.z2), "computeZscale should return finite z2");
  assert.ok(zscale.z2 >= zscale.z1, "computeZscale should return an ordered range");

  const loadedVfile = loaded.fits.vfile;
  adapter.cleanupFITSFile(loaded.fits);
  assert.equal(adapter.vsize(loadedVfile), -1, "cleanupFITSFile should release cached virtual source bytes");
};
