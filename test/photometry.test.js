const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

// Minimal reader for a single-HDU integer/float FITS image (test-only).
function readPrimaryImage(buf) {
  const header = {};
  let off = 0;
  for (;;) {
    const card = buf.toString("latin1", off, off + 80);
    off += 80;
    const key = card.slice(0, 8).trim();
    if (key === "END") break;
    if (card[8] === "=") header[key] = card.slice(10).split("/")[0].replace(/'/g, "").trim();
  }
  off = Math.ceil(off / 2880) * 2880;
  const width = Number(header.NAXIS1);
  const height = Number(header.NAXIS2);
  const bitpix = Number(header.BITPIX);
  const bzero = Number(header.BZERO || 0);
  const bscale = Number(header.BSCALE || 1);
  const n = Math.abs(bitpix) / 8;
  const read = { 16: "readInt16BE", 32: "readInt32BE", "-32": "readFloatBE", "-64": "readDoubleBE" }[bitpix];
  const data = new Float32Array(width * height);
  for (let i = 0; i < data.length; i += 1) data[i] = buf[read](off + i * n) * bscale + bzero;
  return { data, width, height };
}

function addGaussian(image, width, height, cx, cy, sigma, peak) {
  const r = Math.ceil(4 * sigma);
  for (let dy = -r; dy <= r; dy += 1) {
    for (let dx = -r; dx <= r; dx += 1) {
      const x = Math.round(cx) + dx;
      const y = Math.round(cy) + dy;
      if (x < 0 || y < 0 || x >= width || y >= height) continue;
      const dxd = x - cx;
      const dyd = y - cy;
      image[y * width + x] += peak * Math.exp(-(dxd * dxd + dyd * dyd) / (2 * sigma * sigma));
    }
  }
}

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });

  // 1) Synthetic Gaussian field: 5 well-separated stars + flat pedestal.
  const width = 128;
  const height = 128;
  const image = new Float32Array(width * height).fill(100);
  const truth = [
    { x: 32, y: 32, peak: 4500 },
    { x: 96, y: 32, peak: 3000 },
    { x: 32, y: 96, peak: 2000 },
    { x: 96, y: 96, peak: 1500 },
    { x: 64, y: 64, peak: 6000 }
  ];
  const sigma = 1.6;
  for (const t of truth) addGaussian(image, width, height, t.x, t.y, sigma, t.peak);

  const metrics = await Fixi.computeStarMetrics(image, width, height, {
    sigmaThreshold: 5,
    minSize: 3,
    maxRadius: 8
  });

  assert.equal(metrics.count, truth.length, "count should match injected stars");
  assert.equal(metrics.algorithm, "fixi-photometry-v2");
  assert.ok(metrics.background > 90 && metrics.background < 110, "background near pedestal");

  // FWHM expected for sigma=1.6: 2*sqrt(2 ln 2) * 1.6 ~ 3.77
  const fwhmExpected = 2.354820045 * sigma;
  assert.ok(
    Math.abs(metrics.fwhm.median - fwhmExpected) / fwhmExpected < 0.05,
    `fwhm.median (${metrics.fwhm.median}) should be near ${fwhmExpected}`
  );

  // HFR expected for 2D Gaussian: sigma * sqrt(2 ln 2) ~ 1.88
  const hfrExpected = sigma * Math.sqrt(2 * Math.log(2));
  assert.ok(
    Math.abs(metrics.hfr.median - hfrExpected) / hfrExpected < 0.08,
    `hfr.median (${metrics.hfr.median}) should be near ${hfrExpected}`
  );

  // For a Gaussian PSF the two metrics are locked together: FWHM = 2 * HFR.
  // This identity is the cheapest end-to-end sanity check on the pair, and
  // it is what caught the flat-aperture moment bias in the field.
  const ratio = metrics.fwhm.median / metrics.hfr.median;
  assert.ok(
    ratio > 1.9 && ratio < 2.1,
    `fwhm/hfr (${ratio}) should be ~2 for a Gaussian PSF`
  );

  // Brightest star is sorted first.
  assert.ok(metrics.stars[0].peak > metrics.stars[1].peak, "stars sorted by peak descending");
  // Centroids stay near the truth centres (sub-pixel).
  for (const star of metrics.stars) {
    const closest = truth.reduce((best, t) => {
      const d = Math.hypot(star.x - t.x, star.y - t.y);
      return d < best.d ? { d, t } : best;
    }, { d: Infinity, t: null });
    assert.ok(closest.d < 0.6, `star (${star.x}, ${star.y}) should be near truth (${closest.d})`);
  }

  // 2) Flat image: zero stars.
  const flat = new Float32Array(64 * 64).fill(50);
  const flatMetrics = await Fixi.computeStarMetrics(flat, 64, 64);
  assert.equal(flatMetrics.count, 0, "flat field returns no stars");

  // 3) Real raw frame: uncalibrated 300 s H-alpha exposure of M57 (no dark,
  //    no flat). About one pixel in eight carries hundreds of ADU of excess
  //    dark current, the bright-side noise varies across the chip, and the
  //    nebula is a large extended source. fixi-photometry-v1 thresholded a
  //    single global median + MAD level and reported 1631 "stars" here (and
  //    45868 on the full frame). Visual inspection finds ~20-30 real ones.
  const raw = readPrimaryImage(
    fs.readFileSync(path.join(__dirname, "data", "fits", "WEO-M57-Ha-raw-crop.fits"))
  );
  assert.equal(raw.width, 1024);
  const rawMetrics = await Fixi.computeStarMetrics(raw.data, raw.width, raw.height);
  assert.ok(
    rawMetrics.count >= 12 && rawMetrics.count <= 45,
    `raw M57 frame: expected ~20-30 stars, got ${rawMetrics.count}`
  );
  // Stars on this frame are ~6-8 px FWHM. Noise blobs measured in a 12 px
  // aperture come out at 15-20 px, so the median is a check on purity too.
  assert.ok(
    rawMetrics.fwhm.median > 5 && rawMetrics.fwhm.median < 10,
    `raw M57 frame: fwhm.median ${rawMetrics.fwhm.median} should be ~6-8 px`
  );

  console.log(
    `photometry: ${metrics.count} stars, hfr=${metrics.hfr.median.toFixed(2)}, fwhm=${metrics.fwhm.median.toFixed(2)}`
  );
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
