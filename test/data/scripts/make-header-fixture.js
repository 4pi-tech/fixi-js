// Builds test/data/fits/header-conventions.fits (deterministic): a 3 x 1
// BITPIX 64 image whose header exercises the card rules of spec 4.
// Usage: node test/data/scripts/make-header-fixture.js
//   BZERO = 9223372036854775808 (unsigned 64-bit convention, beyond i64),
//   a long string over three CONTINUE cards (LONGSTRN convention), a complex
//   value, an undefined value, quotes and slashes inside strings, a D
//   exponent, HIERARCH cards with and without blanks around '=', HISTORY /
//   COMMENT and a blank card.
const fs = require("node:fs");
const path = require("node:path");

const card = (text) => {
  if (text.length > 80) throw new Error(`card longer than 80: ${text}`);
  return text.padEnd(80, " ");
};
const kv = (k, v, c) => card(`${k.padEnd(8, " ")}= ${String(v).padStart(20, " ")}${c ? ` / ${c}` : ""}`);
const ks = (k, v, c) => card(`${k.padEnd(8, " ")}= ${`'${v.replace(/'/g, "''").padEnd(8, " ")}'`.padEnd(20, " ")}${c ? ` / ${c}` : ""}`);

const cards = [
  kv("SIMPLE", "T", "conforms to FITS standard"),
  kv("BITPIX", 64, "64-bit integers"),
  kv("NAXIS", 2),
  kv("NAXIS1", 3),
  kv("NAXIS2", 1),
  kv("EXTEND", "T"),
  kv("BZERO", "9223372036854775808", "unsigned 64-bit convention"),
  kv("BSCALE", 1),
  ks("LONGSTRN", "OGIP 1.0", "long strings use CONTINUE"),
  card("LONGSTR = 'This keyword value is longer than one card can hold, so it starts &'"),
  card("CONTINUE  'here, goes on with an embedded quote: it''s here &'"),
  card("CONTINUE  'and ends on the third card.' / comment of the last piece"),
  ks("OBJECT", "O'Brien / field 7", "quote and slash in a string"),
  ks("EMPTY", ""),
  kv("CPLX", "(1.5, -2.25)", "complex value"),
  card("UNDEF   =                      / undefined value"),
  kv("DEXP", "1.25D-3", "Fortran D exponent"),
  kv("FREEINT", "  42"),
  card("HIERARCH ESO DET CHIP NAME = 'CCD-44' / chip name"),
  card("HIERARCH ESO TEL AIRM START=1.234 / no blanks around ="),
  card("HIERARCH ESO DET WIN1 BINX = 2"),
  card("HISTORY   first processing step"),
  card("COMMENT   a free comment"),
  card(""),
  card("HISTORY   second processing step"),
  card("END"),
];
let head = Buffer.from(cards.join(""), "latin1");
head = Buffer.concat([head, Buffer.alloc((2880 - (head.length % 2880)) % 2880, 0x20)]);

// Stored signed values; physical = stored + 2^63: 0, 1, 2^64 - 1.
const data = Buffer.alloc(2880, 0);
const stored = [-(2n ** 63n), -(2n ** 63n) + 1n, 2n ** 63n - 1n];
stored.forEach((v, i) => data.writeBigInt64BE(v, i * 8));

const file = path.join(__dirname, "..", "fits", "header-conventions.fits");
fs.writeFileSync(file, Buffer.concat([head, data]));
console.log(`wrote ${file} (${fs.statSync(file).size} bytes)`);
