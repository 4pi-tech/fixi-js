// Regenerates test/data/fits/bayer-rggb.fits from test/helpers/fits-builders.js.
// Usage: node test/data/scripts/make-bayer-fixture.js
const fs = require("node:fs");
const path = require("node:path");
const { makeBayerFITS } = require("../../helpers/fits-builders");

const out = path.join(__dirname, "..", "fits", "bayer-rggb.fits");
fs.writeFileSync(out, makeBayerFITS());
console.log(`wrote ${out}`);
