// Builds the table fixtures in test/data/tables/ (deterministic).
// Usage: node test/data/scripts/make-table-fixtures.js
//   events.fits   5000-row event list (BINTABLE) with a sky WCS on X / Y
//   columns.fits  every BINTABLE type: repeats, TDIM, TNULL, TSCAL / TZERO
//                 (unsigned convention), P and Q variable-length columns
//   ascii.fits    ASCII TABLE (TBCOL, Aw / Iw / Fw.d / Ew.d / Dw.d, TNULL)
const fs = require("node:fs");
const path = require("node:path");

const out = path.join(__dirname, "..", "tables");
fs.mkdirSync(out, { recursive: true });

const card = (text) => String(text).slice(0, 80).padEnd(80, " ");
const kv = (k, v, c) => card(`${k.padEnd(8, " ")}= ${String(v).padStart(20, " ")}${c ? ` / ${c}` : ""}`);
const ks = (k, v, c) => card(`${k.padEnd(8, " ")}= ${`'${String(v).replace(/'/g, "''").padEnd(8, " ")}'`.padEnd(20, " ")}${c ? ` / ${c}` : ""}`);
const kb = (k, v) => card(`${k.padEnd(8, " ")}= ${(v ? "T" : "F").padStart(20, " ")}`);
const block = (buf, fill) => Buffer.concat([buf, Buffer.alloc((2880 - (buf.length % 2880)) % 2880, fill)]);
const header = (cards) => block(Buffer.from(cards.concat([card("END")]).join(""), "latin1"), 0x20);
const primary = () => header([kb("SIMPLE", true), kv("BITPIX", 8), kv("NAXIS", 0), kb("EXTEND", true)]);

let seed = 0x2545f491;
function rand() {
  seed ^= seed << 13;
  seed ^= seed >>> 17;
  seed ^= seed << 5;
  return (seed >>> 0) / 4294967296;
}
function gauss() {
  return Math.sqrt(-2 * Math.log(rand() + 1e-12)) * Math.cos(2 * Math.PI * rand());
}

function write(name, parts) {
  const file = path.join(out, name);
  fs.writeFileSync(file, Buffer.concat(parts));
  console.log(`wrote ${file} (${fs.statSync(file).size} bytes)`);
}

// ------------------------------------------------------------ events.fits
{
  const rows = 5000;
  // TIME 1D | X 1E | Y 1E | PHA 1J | PI 1I | CCD_ID 1B | GRADE 1K | FLAG 1L | NAME 6A | STATUS 8X
  const width = 8 + 4 + 4 + 4 + 2 + 1 + 8 + 1 + 6 + 1;
  const data = Buffer.alloc(rows * width);
  const sources = [[4096, 4096, 300], [3900, 4250, 60], [4400, 3800, 40]];
  for (let r = 0; r < rows; r += 1) {
    let o = r * width;
    const s = sources[r % 7 === 0 ? 1 : r % 11 === 0 ? 2 : 0];
    const x = s[0] + gauss() * s[2] * (r % 7 === 0 || r % 11 === 0 ? 1 : 1.5);
    const y = s[1] + gauss() * s[2] * (r % 7 === 0 || r % 11 === 0 ? 1 : 1.5);
    const pha = Math.max(1, Math.min(4096, Math.round(20 + rand() * 400 + (r % 13) * 3)));
    data.writeDoubleBE(1e8 + r * 0.25 + rand() * 0.01, o); o += 8;
    data.writeFloatBE(x, o); o += 4;
    data.writeFloatBE(y, o); o += 4;
    data.writeInt32BE(pha, o); o += 4;
    data.writeInt16BE(Math.round(pha / 14.6), o); o += 2;
    data.writeUInt8([0, 1, 2, 3, 6, 7][r % 6], o); o += 1;
    data.writeBigInt64BE(BigInt(r % 9) * 1000000000000n + BigInt(r), o); o += 8;
    data.write(r % 5 === 0 ? "T" : "F", o, "latin1"); o += 1;
    // Numeric strings, some blank or not numbers.
    const name = r % 17 === 0 ? "      " : r % 19 === 0 ? "n/a   " : String((pha / 10).toFixed(1)).padEnd(6, " ");
    data.write(name, o, "latin1"); o += 6;
    data.writeUInt8((r * 37) & 0xff, o); o += 1;
  }
  const cols = [
    ["TIME", "1D", { TUNIT: "s" }],
    ["X", "1E", { TLMIN: 0.5, TLMAX: 8192.5, TCTYP: "'RA---TAN'", TCRVL: 83.6331, TCRPX: 4096.5, TCDLT: -0.000136667 }],
    ["Y", "1E", { TLMIN: 0.5, TLMAX: 8192.5, TCTYP: "'DEC--TAN'", TCRVL: 22.0145, TCRPX: 4096.5, TCDLT: 0.000136667 }],
    ["PHA", "1J", { TLMIN: 1, TLMAX: 4096, TUNIT: "chan" }],
    ["PI", "1I", { TLMIN: 1, TLMAX: 1024 }],
    ["CCD_ID", "1B", {}],
    ["GRADE", "1K", {}],
    ["FLAG", "1L", {}],
    ["NAME", "6A", {}],
    ["STATUS", "8X", {}]
  ];
  const cards = [ks("XTENSION", "BINTABLE"), kv("BITPIX", 8), kv("NAXIS", 2), kv("NAXIS1", width), kv("NAXIS2", rows), kv("PCOUNT", 0), kv("GCOUNT", 1), kv("TFIELDS", cols.length), ks("EXTNAME", "EVENTS")];
  cols.forEach(([n, f, extra], i) => {
    cards.push(ks(`TTYPE${i + 1}`, n), ks(`TFORM${i + 1}`, f));
    for (const [k, v] of Object.entries(extra)) {
      cards.push(typeof v === "string" && v.startsWith("'") ? card(`${(k + (i + 1)).padEnd(8)}= ${v}`) : typeof v === "string" ? ks(k + (i + 1), v) : kv(k + (i + 1), v));
    }
  });
  cards.push(ks("TELESCOP", "FIXI"), card("COMMENT synthetic event list for fixi table tests"));
  write("events.fits", [primary(), header(cards), block(data, 0)]);
}

// ----------------------------------------------------------- columns.fits
{
  const rows = 30;
  // Fixed part: L | 12X | B | I(TZERO 32768) | J(TNULL, TSCAL/TZERO) | K | E | D | C | M | 4A |
  //             3J | 6E (TDIM (3,2)) | 1PJ(5) | 1QD(4)
  const fixed = [
    ["FLAG", "1L", 1], ["BITS", "12X", 2], ["BYTE", "1B", 1], ["USHORT", "1I", 2], ["SCALED", "1J", 4],
    ["BIG", "1K", 8], ["FLT", "1E", 4], ["DBL", "1D", 8], ["CPX", "1C", 8], ["DCPX", "1M", 16],
    ["TEXT", "4A", 4], ["TRIPLE", "3J", 12], ["MATRIX", "6E", 24], ["VARJ", "1PJ(5)", 8], ["VARD", "1QD(4)", 16]
  ];
  const width = fixed.reduce((a, c) => a + c[2], 0);
  const data = Buffer.alloc(rows * width);
  const heap = [];
  let heapLen = 0;
  for (let r = 0; r < rows; r += 1) {
    let o = r * width;
    data.write(r % 3 === 0 ? "T" : r % 3 === 1 ? "F" : "\0", o, "latin1"); o += 1;
    data.writeUInt16BE((0xabc0 + r) & 0xfff0, o); o += 2;
    data.writeUInt8((r * 9) & 0xff, o); o += 1;
    data.writeInt16BE(((r * 2000) & 0xffff) - 32768, o); o += 2; // unsigned via TZERO 32768
    data.writeInt32BE(r % 7 === 0 ? -999 : r * 3 - 40, o); o += 4; // TNULL -999, TSCAL 0.5, TZERO 10
    data.writeBigInt64BE(r % 2 ? 9007199254740993n + BigInt(r) : -BigInt(r) * 123456789012n, o); o += 8;
    data.writeFloatBE(r === 4 ? NaN : r / 3, o); o += 4;
    data.writeDoubleBE(r === 5 ? NaN : Math.PI * r + 1e-12, o); o += 8;
    data.writeFloatBE(r, o); data.writeFloatBE(-r / 2, o + 4); o += 8;
    data.writeDoubleBE(r / 7, o); data.writeDoubleBE(-r * 1e10, o + 8); o += 16;
    data.write(["ab", "cd e", "", "xyz!"][r % 4].padEnd(4, " "), o, "latin1"); o += 4;
    for (let k = 0; k < 3; k += 1) { data.writeInt32BE(r * 10 + k, o); o += 4; }
    for (let k = 0; k < 6; k += 1) { data.writeFloatBE(r + k / 10, o); o += 4; }
    // VARJ: r % 6 elements (0..5), VARD: r % 5 elements (0..4).
    const nj = r % 6;
    const bj = Buffer.alloc(nj * 4);
    for (let k = 0; k < nj; k += 1) bj.writeInt32BE(r * 100 + k, k * 4);
    data.writeInt32BE(nj, o); data.writeInt32BE(nj ? heapLen : 0, o + 4); o += 8;
    if (nj) { heap.push(bj); heapLen += bj.length; }
    const nd = r % 5;
    const bd = Buffer.alloc(nd * 8);
    for (let k = 0; k < nd; k += 1) bd.writeDoubleBE(r + k / 4, k * 8);
    data.writeBigInt64BE(BigInt(nd), o); data.writeBigInt64BE(BigInt(nd ? heapLen : 0), o + 8); o += 16;
    if (nd) { heap.push(bd); heapLen += bd.length; }
  }
  const cards = [ks("XTENSION", "BINTABLE"), kv("BITPIX", 8), kv("NAXIS", 2), kv("NAXIS1", width), kv("NAXIS2", rows), kv("PCOUNT", heapLen), kv("GCOUNT", 1), kv("TFIELDS", fixed.length), ks("EXTNAME", "COLUMNS")];
  fixed.forEach(([n, f], i) => cards.push(ks(`TTYPE${i + 1}`, n), ks(`TFORM${i + 1}`, f)));
  cards.push(kv("TZERO4", 32768), kv("TNULL5", -999), kv("TSCAL5", 0.5), kv("TZERO5", 10), ks("TDIM13", "(3,2)"), ks("TUNIT7", "m/s"));
  write("columns.fits", [primary(), header(cards), block(Buffer.concat([data].concat(heap)), 0)]);
}

// ------------------------------------------------------------- ascii.fits
{
  const rows = 20;
  // NAME A10 @1 | COUNT I6 @12 | RATE F8.3 @19 | FLUX E12.4 @28 | MASS D15.7 @41
  const width = 55;
  const lines = [];
  for (let r = 0; r < rows; r += 1) {
    const name = ["alpha", "beta", "gamma", "", "delta eps"][r % 5].padEnd(10, " ");
    const count = r % 6 === 0 ? "******" : String(r * 7 - 30).padStart(6, " ");
    const rate = (r * 1.125 - 3).toFixed(3).padStart(8, " ");
    const flux = (r * 1.5e-13).toExponential(4).replace("e", "E").padStart(12, " ");
    const mass = (r * 2.25e30).toExponential(7).replace("e", "D").padStart(15, " ");
    const line = `${name} ${count} ${rate} ${flux} ${mass}`;
    lines.push(line.padEnd(width, " ").slice(0, width));
  }
  const cols = [["NAME", "A10", 1], ["COUNT", "I6", 12], ["RATE", "F8.3", 19], ["FLUX", "E12.4", 28], ["MASS", "D15.7", 41]];
  const cards = [ks("XTENSION", "TABLE"), kv("BITPIX", 8), kv("NAXIS", 2), kv("NAXIS1", width), kv("NAXIS2", rows), kv("PCOUNT", 0), kv("GCOUNT", 1), kv("TFIELDS", cols.length), ks("EXTNAME", "CATALOG")];
  cols.forEach(([n, f, c], i) => cards.push(ks(`TTYPE${i + 1}`, n), ks(`TFORM${i + 1}`, f), kv(`TBCOL${i + 1}`, c)));
  cards.push(ks("TNULL2", "******"), ks("TUNIT3", "Hz"));
  write("ascii.fits", [primary(), header(cards), block(Buffer.from(lines.join(""), "latin1"), 0x20)]);
}
