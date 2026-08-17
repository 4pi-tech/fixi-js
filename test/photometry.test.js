const assert = require("node:assert/strict");
const path = require("node:path");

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
  assert.equal(metrics.algorithm, "fixi-photometry-v1");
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

  console.log(
    `photometry: ${metrics.count} stars, hfr=${metrics.hfr.median.toFixed(2)}, fwhm=${metrics.fwhm.median.toFixed(2)}`
  );
}

run().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
