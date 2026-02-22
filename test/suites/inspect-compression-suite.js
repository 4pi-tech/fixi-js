module.exports = async function runInspectCompressionSuite(ctx) {
  const { assert, Fixi, bzip2Bytes, distDir, fitsBytes, gzipBytes } = ctx;

  const summary = await Fixi.inspectFITS(fitsBytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(summary, "summary should be returned");
  assert.ok(Array.isArray(summary.hdus), "summary.hdus should be an array");
  assert.ok(summary.hdus.length > 0, "summary should contain at least one HDU");

  const firstImage = summary.hdus.find((hdu) => hdu.kind === "image");
  assert.ok(firstImage, "summary should include an image HDU");

  const gzSummary = await Fixi.inspectFITS(gzipBytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(gzSummary.hdus.some((hdu) => hdu.kind === "image"), "gzip fixture should expose an image HDU");

  let customBzip2DecoderCalls = 0;
  Fixi.registerCompressionDecoder("bzip2", (bytes) => {
    customBzip2DecoderCalls += 1;
    assert.ok(bytes instanceof Uint8Array, "custom bzip2 decoder should receive Uint8Array");
    return fitsBytes;
  });

  const customBzSummary = await Fixi.inspectFITS(bzip2Bytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(
    customBzSummary.hdus.some((hdu) => hdu.kind === "image"),
    "custom bzip2 decoder should return a valid image HDU"
  );
  assert.equal(customBzip2DecoderCalls, 1, "custom bzip2 decoder should be used exactly once");
  assert.equal(Fixi.unregisterCompressionDecoder("bzip2"), true, "custom decoder should be removable");

  const bzSummary = await Fixi.inspectFITS(bzip2Bytes, {
    baseURL: distDir,
    fitsCompliance: "strict"
  });
  assert.ok(bzSummary.hdus.some((hdu) => hdu.kind === "image"), "bzip2 fixture should expose an image HDU");

  ctx.summary = summary;
  ctx.firstImage = firstImage;
};
