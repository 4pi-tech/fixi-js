// Header cards through the public API (spec 4): Fixi.getHeader, CONTINUE,
// HIERARCH, value types, and the JS9 header object.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const read = (rel) => new Uint8Array(fs.readFileSync(path.join(__dirname, "data", rel)));

// See test/tables.test.js: reported errors also leave an unhandled rejection.
process.on("unhandledRejection", () => {});

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  const opts = { baseURL: distDir, fitsCompliance: "strict" };
  await Fixi.init({ baseURL: distDir });

  // 1) Every value type, in file order.
  const conventions = read("fits/header-conventions.fits");
  const cards = await Fixi.getHeader(conventions, 0, opts);
  const by = (k) => cards.find((c) => c.keyword === k);
  assert.deepEqual(cards.slice(0, 2).map((c) => c.keyword), ["SIMPLE", "BITPIX"]);
  assert.ok(!cards.some((c) => c.keyword === "END"), "END is left out");
  assert.deepEqual(by("SIMPLE"), {
    keyword: "SIMPLE", kind: "value", value: true, valueType: "logical", comment: "conforms to FITS standard"
  });
  assert.deepEqual([by("BZERO").value, by("BZERO").valueType], ["9223372036854775808", "biginteger"]);
  assert.deepEqual([by("CPLX").value, by("CPLX").valueType], [[1.5, -2.25], "complex"]);
  assert.deepEqual([by("UNDEF").value, by("UNDEF").valueType, by("UNDEF").comment], [null, "undefined", "undefined value"]);
  assert.equal(by("DEXP").value, 1.25e-3);
  assert.equal(by("OBJECT").value, "O'Brien / field 7");
  const long = by("LONGSTR");
  assert.match(long.value, /^This keyword value .* it's here and ends on the third card\.$/);
  assert.equal(long.comment, "comment of the last piece");
  assert.ok(!cards.some((c) => c.keyword === "CONTINUE"), "CONTINUE cards are folded into LONGSTR");
  assert.deepEqual(
    [by("ESO DET CHIP NAME").kind, by("ESO DET CHIP NAME").value, by("ESO TEL AIRM START").value],
    ["hierarch", "CCD-44", 1.234]
  );
  const history = cards.filter((c) => c.keyword === "HISTORY").map((c) => c.comment);
  assert.deepEqual(history, ["first processing step", "second processing step"]);
  assert.ok(cards.some((c) => c.keyword === "" && c.kind === "commentary"), "blank card kept");

  // 2) The JS9 header object: joined long string, HIERARCH keys, HISTORY__n,
  //    big integers still numbers there.
  const hdu = await Fixi.extractHDU(conventions, 0, opts);
  assert.equal(hdu.head.LONGSTR, long.value);
  assert.equal(hdu.head["ESO DET CHIP NAME"], "CCD-44");
  assert.equal(hdu.head.HISTORY__1, "second processing step");
  assert.equal(hdu.head.BZERO, 9223372036854775808);

  // 3) A real ESO header.
  const eso = await Fixi.getHeader(read("fits/arc001.fts"), 0, opts);
  assert.ok(eso.filter((c) => c.kind === "hierarch").length > 50);
  assert.equal(eso.find((c) => c.keyword === "ESO DET CHIP1 NAME").value, "TK1024EB4");

  // 4) A tile-compressed image: the image header, not the table's.
  const fz = await Fixi.getHeader(read("compressed/tiles/int16.rice.fits.fz"), 1, opts);
  assert.equal(fz.find((c) => c.keyword === "BITPIX").value, 16);
  assert.ok(!fz.some((c) => c.keyword === "ZCMPTYPE"));

  // 5) Errors.
  await assert.rejects(Fixi.getHeader(conventions, 5, opts), /index|range/i);

  console.log(`header API tests passed (${cards.length} cards)`);
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
