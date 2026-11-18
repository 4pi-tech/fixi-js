// Builds the small uncompressed images that make-fpack-fixtures.sh packs.
// Usage: node test/data/scripts/make-fpack-sources.js <out-dir>
// All derived deterministically from fits/WEO-M57-Ha-raw-crop.fits.
const fs = require("node:fs");
const path = require("node:path");

const outDir = process.argv[2];
if (!outDir) throw new Error("usage: make-fpack-sources.js <out-dir>");

function card(text) {
  return text.slice(0, 80).padEnd(80, " ");
}
const kv = (k, v) => card(`${k.padEnd(8, " ")}= ${String(v).padStart(20, " ")}`);
const ks = (k, v) => card(`${k.padEnd(8, " ")}= ${`'${v}'`.padEnd(20, " ")}`);

function writeFits(name, cards, data) {
  let header = cards.concat([card("END")]).join("");
  header = header.padEnd(Math.ceil(header.length / 2880) * 2880, " ");
  const pad = Buffer.alloc((2880 - (data.length % 2880)) % 2880);
  fs.writeFileSync(path.join(outDir, name), Buffer.concat([Buffer.from(header, "latin1"), data, pad]));
}

// Source: 1024x1024 BITPIX 16, BZERO 32768. Crop 300x200 at (362, 412):
// sizes that are not multiples of the tile sizes, so edge tiles are short.
const src = fs.readFileSync(path.join(__dirname, "..", "fits", "WEO-M57-Ha-raw-crop.fits"));
const W = 300, H = 200, X0 = 362, Y0 = 412, SRCW = 1024, DATA = 2880;
const raw = new Int16Array(W * H);
for (let y = 0; y < H; y += 1) {
  for (let x = 0; x < W; x += 1) {
    raw[y * W + x] = src.readInt16BE(DATA + ((Y0 + y) * SRCW + X0 + x) * 2);
  }
}
const common = [kv("NAXIS", 2), kv("NAXIS1", W), kv("NAXIS2", H)];
const obj = [ks("OBJECT", "M57 crop"), ks("FILTER", "Ha"), card("HISTORY fixi test fixture, see test/data/README.md")];

// int16.fits: the raw crop, BZERO 32768 (unsigned convention).
{
  const buf = Buffer.alloc(W * H * 2);
  raw.forEach((v, i) => buf.writeInt16BE(v, i * 2));
  writeFits("int16.fits", [kv("SIMPLE", "T"), kv("BITPIX", 16)].concat(common, [kv("BZERO", 32768), kv("BSCALE", 1)], obj), buf);
}

// int16-blank.fits: same, with BLANK = -32768 on a few pixels (raw -32768
// is physical 0, which a real frame never reaches).
{
  const buf = Buffer.alloc(W * H * 2);
  raw.forEach((v, i) => buf.writeInt16BE(i % 997 === 0 ? -32768 : v, i * 2));
  writeFits("int16-blank.fits", [kv("SIMPLE", "T"), kv("BITPIX", 16)].concat(common, [kv("BZERO", 32768), kv("BLANK", -32768)], obj), buf);
}

// float32.fits: physical values as floats, background-subtracted so there
// are negative values and the noise sits around zero.
const phys = Float32Array.from(raw, (v) => v + 32768 - 1200 + 0.37);
{
  const buf = Buffer.alloc(W * H * 4);
  phys.forEach((v, i) => buf.writeFloatBE(v, i * 4));
  writeFits("float32.fits", [kv("SIMPLE", "T"), kv("BITPIX", -32)].concat(common, obj), buf);
}

// float32-nan.fits: with a NaN block and scattered NaN pixels, and exact
// zeros (SUBTRACTIVE_DITHER_2 keeps those exact).
{
  const buf = Buffer.alloc(W * H * 4);
  phys.forEach((v, i) => {
    const x = i % W, y = Math.floor(i / W);
    let out = v;
    if ((x >= 40 && x < 70 && y >= 20 && y < 45) || i % 1009 === 0) out = NaN;
    else if (i % 503 === 0) out = 0;
    buf.writeFloatBE(out, i * 4);
  });
  writeFits("float32-nan.fits", [kv("SIMPLE", "T"), kv("BITPIX", -32)].concat(common, obj), buf);
}

// mask-i16.fits: small positive integer mask for PLIO (values 0..5).
{
  const w = 128, h = 96;
  const buf = Buffer.alloc(w * h * 2);
  for (let i = 0; i < w * h; i += 1) {
    const x = i % w, y = Math.floor(i / w);
    const v = (x > 30 && x < 90 && y > 20 && y < 70 ? 1 : 0) + (x % 37 === 0 ? 2 : 0) + ((x * y) % 211 === 0 ? 3 : 0);
    buf.writeInt16BE(v, i * 2);
  }
  writeFits("mask-i16.fits", [kv("SIMPLE", "T"), kv("BITPIX", 16), kv("NAXIS", 2), kv("NAXIS1", w), kv("NAXIS2", h)], buf);
}
