// Header editing (spec 11, phase 1) through the public API, on Blobs as a
// browser would: editableCards, editHeader, editedBlob; the data untouched.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

async function run() {
  const Fixi = require("../dist/fixi.js");
  const distDir = path.join(__dirname, "..", "dist");
  await Fixi.init({ baseURL: distDir });
  const asBlob = (bytes) => new Blob([bytes]);
  const bytesOf = async (blob) => new Uint8Array(await blob.arrayBuffer());

  for (const name of ["M31.fits", "WEO-M57-Ha-raw-crop.fits", "arc001.fts", "header-conventions.fits"]) {
    const original = fs.readFileSync(path.join(__dirname, "data", "fits", name));
    const blob = asBlob(original);
    const doc = await Fixi.open(blob, { baseURL: distDir });
    const cards = await doc.editableCards(0);
    assert.ok(cards.length > 0, name);
    assert.ok(cards.every((c) => !["SIMPLE", "BITPIX", "NAXIS", "NAXIS1", "BZERO", "CHECKSUM"].includes(c.keyword)), name);
    const same = cards.map((c) => ({ keyword: c.keyword, value: c.value, valueType: c.valueType, comment: c.comment, original: c.position }));

    // Nothing changed: the same bytes.
    // A checksum that was already wrong comes back recomputed (and reported):
    // only then may an unchanged header differ.
    const unchanged = await doc.editHeader(0, same);
    if (!unchanged.warnings.some((w) => w.code === "checksum_was_invalid")) {
      assert.deepEqual(await bytesOf(Fixi.editedBlob(blob, unchanged)), new Uint8Array(original), `${name}: unchanged`);
    } else {
      console.log(`  ${name}: its checksum was already wrong before the edit (reported)`);
    }

    // A changed, a new and a removed card.
    const edits = same.filter((c) => c.keyword !== "HISTORY");
    edits.push({ keyword: "OBJECT", value: "edited by fixi", valueType: "string", comment: "test" });
    edits.push({ keyword: "AIRMASS", value: 1.5 });
    const result = await doc.editHeader(0, edits);
    const edited = Fixi.editedBlob(blob, result);
    assert.equal(edited.size, result.length);
    const header = await Fixi.getHeader(await bytesOf(edited), 0, { baseURL: distDir });
    assert.equal(header.find((c) => c.keyword === "AIRMASS").value, 1.5, name);
    assert.ok(header.some((c) => c.keyword === "OBJECT" && c.value === "edited by fixi"), name);
    assert.ok(!header.some((c) => c.keyword === "HISTORY"), name);
    const before = await Fixi.readImage(original, 0, { baseURL: distDir }).catch(() => null);
    if (before) {
      const after = await Fixi.readImage(await bytesOf(edited), 0, { baseURL: distDir });
      assert.deepEqual(after.data, before.data, `${name}: same pixels`);
    }
    doc.close();
  }

  // A tile-compressed image (phase 2): its own cards edited, its tiles untouched.
  const fz = fs.readFileSync(path.join(__dirname, "data", "compressed", "tiles", "int16-blank.rice.fits.fz"));
  const fzDoc = await Fixi.open(asBlob(fz), { baseURL: distDir });
  const fzCards = await fzDoc.editableCards(1);
  assert.ok(!fzCards.some((c) => /^(Z|TTYPE|TFORM)/.test(c.keyword) && c.keyword !== "ZEROPT"), "compression keywords locked");
  const fzEdits = fzCards.map((c) => ({ keyword: c.keyword, value: c.keyword === "OBJECT" ? "edited" : c.value, valueType: c.valueType, comment: c.comment, original: c.position }));
  const fzEdited = await bytesOf(Fixi.editedBlob(asBlob(fz), await fzDoc.editHeader(1, fzEdits)));
  const fzHeader = await Fixi.getHeader(fzEdited, 1, { baseURL: distDir });
  assert.equal(fzHeader.find((c) => c.keyword === "OBJECT").value, "edited");
  const fzBefore = await Fixi.readImage(fz, 1, { baseURL: distDir, output: "native" });
  const fzAfter = await Fixi.readImage(fzEdited, 1, { baseURL: distDir, output: "native" });
  assert.deepEqual(fzAfter.data, fzBefore.data, "same pixels after editing a compressed header");
  await assert.rejects(fzDoc.editHeader(1, [...fzEdits, { keyword: "ZCMPTYPE", value: "GZIP_1" }]), /ZCMPTYPE/);
  fzDoc.close();

  // XISF (phase 3): the image's FITS keywords edited in the XML, the blocks untouched.
  const xisf = fs.readFileSync(path.join(__dirname, "data", "xisf", "MasterDark480s2x2.xisf"));
  const xDoc = await Fixi.open(asBlob(xisf), { baseURL: distDir });
  const xCards = await xDoc.editableCards(0);
  const xSame = xCards.map((c) => ({ keyword: c.keyword, value: c.value, valueType: c.valueType, comment: c.comment, original: c.position }));
  assert.deepEqual(await bytesOf(Fixi.editedBlob(asBlob(xisf), await xDoc.editHeader(0, xSame))), new Uint8Array(xisf), "XISF unchanged");
  const xEdits = [...xSame, { keyword: "OBSERVER", value: "fixi", valueType: "string" }];
  const xEdited = await bytesOf(Fixi.editedBlob(asBlob(xisf), await xDoc.editHeader(0, xEdits)));
  assert.equal(xEdited.length, xisf.length, "fits before the first block");
  assert.ok((await Fixi.getHeader(xEdited, 0, { baseURL: distDir })).some((c) => c.keyword === "OBSERVER" && c.value === "fixi"));
  xDoc.close();

  // Refused: a locked keyword.
  const small = asBlob(fs.readFileSync(path.join(__dirname, "data", "fits", "M31.fits")));
  const doc = await Fixi.open(small, { baseURL: distDir });
  await assert.rejects(doc.editHeader(0, [{ keyword: "BITPIX", value: 8 }]), /BITPIX/);
  doc.close();

  // A 50 MB frame: the edit reads and copies none of its data.
  const cards = ["SIMPLE  =                    T", "BITPIX  =                    8", "NAXIS   =                    1",
    `NAXIS1  = ${String(50 * 1024 * 1024).padStart(20)}`, "OBJECT  = 'BIG     '", "END"].map((c) => c.padEnd(80)).join("");
  const head = Buffer.from(cards.padEnd(2880));
  const dataLength = Math.ceil((50 * 1024 * 1024) / 2880) * 2880;
  const big = new Blob([head, new Uint8Array(dataLength)]);
  global.gc && global.gc();
  const memoryBefore = process.memoryUsage().arrayBuffers;
  const bigDoc = await Fixi.open(big, { baseURL: distDir });
  const bigCards = await bigDoc.editableCards(0);
  const bigEdit = await bigDoc.editHeader(0, [...bigCards.map((c) => ({ keyword: c.keyword, value: "HUGE", valueType: "string", original: c.position }))]);
  const out = Fixi.editedBlob(big, bigEdit);
  const grown = process.memoryUsage().arrayBuffers - memoryBefore;
  assert.equal(out.size, big.size);
  assert.ok(grown < 10 * 1024 * 1024, `the edit allocated ${grown} bytes`);
  assert.equal(new TextDecoder().decode(await out.slice(320, 340).arrayBuffer()).slice(0, 19), "OBJECT  = 'HUGE    ");
  bigDoc.close();

  console.log("edit-header.test.js: ok");
}

run().catch((error) => {
  console.error(error);
  process.exit(1);
});
