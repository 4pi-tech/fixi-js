// Regenerates test/data/fits/blank-i16.fits from test/helpers/fits-builders.js.
// Usage: node test/data/scripts/make-blank-i16.js
const fs = require("node:fs");
const path = require("node:path");
const { makeBlankI16FITS } = require("../../helpers/fits-builders");

const out = path.join(__dirname, "..", "fits", "blank-i16.fits");
fs.writeFileSync(out, makeBlankI16FITS());
console.log(`wrote ${out}`);
