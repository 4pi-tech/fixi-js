// Table-binning cases shared by the golden recorder (old TypeScript path)
// and test/table-golden.test.js (new Rust path).
const fs = require("node:fs");
const path = require("node:path");
const { makeSyntheticTableFITS } = require("./fits-builders");

const events = () => new Uint8Array(fs.readFileSync(path.join(__dirname, "..", "data", "tables", "events.fits")));
const synthetic = () => new Uint8Array(makeSyntheticTableFITS());

const FILTERS = [
  "PHA=100:200",
  "PHA = 100 : 200",
  "PHA=300:",
  "PI=:10",
  "pha=50:150 && pi=:5",
  "x=4000.5:4100.25",
  "pha > 100 && pi < 20",
  "x > 4100 || y < 3900",
  "abs(x - 4096) < 100 && abs(y - 4096) < 100",
  "sqrt(pow(x - 3900, 2) + pow(y - 4250, 2)) < 120",
  "pha % 7 == 3",
  "!(ccd_id == 7)",
  "-x < -4200",
  "time >= 100000500",
  "max(pha, pi * 20) > 300",
  "min(x, y) > 4000",
  "round(x / 10) * 10 == 4100",
  "round(pha / 2 + 0.5) == 101",
  "floor(y) != ceil(y)",
  "flag",
  "!flag",
  "grade > 4000000000000",
  "name > 20",
  "status % 2 == 1",
  "log10(pha) > 2.3 && exp(pi / 100) < 1.1",
  "log(pha) < 4",
  "atan2(y - 4096, x - 4096) > 0",
  "cos(x) > 0.5 || sin(y) < -0.5 || tan(pha) > 1",
  "asin(pi / 30) > 0.3 && acos(pi / 30) < 1.2 && atan(pha) > 1.5",
  "trunc(pha / 100) == 2",
  "(pha + pi) * 2 / 3 - 1 >= 150",
  "true",
  "false",
  "1e2 < pha",
  "pha / 0 > 1",
  "PHA != 100 && Pha >= 99.5"
];

const OPTIONS = [
  { name: "default", options: {} },
  { name: "bin2", options: { bin: 2, xdim: 2048, ydim: 2048 } },
  { name: "bin4-centred", options: { bin: 4, xcen: 4000, ycen: 4200, xdim: 1024, ydim: 1024 } },
  { name: "bin-half", options: { bin: -2, xdim: 512, ydim: 512, xcen: 4096, ycen: 4096 } },
  { name: "pha-pi", options: { columns: "PHA PI", bin: 1, xdim: 512, ydim: 512, xcen: 200, ycen: 15 } },
  { name: "pi-only", options: { columns: "pi", bin: 8 } },
  { name: "lower-case", options: { columns: "x,y", bin: 16 } }
];

const TABLE_CASES = []
  .concat(
    FILTERS.map((filter) => ({ name: `events filter ${filter}`, bytes: events, options: { filter, bin: 8 } })),
    OPTIONS.map((o) => ({ name: `events ${o.name}`, bytes: events, options: o.options })),
    OPTIONS.slice(1, 3).map((o) => ({ name: `events ${o.name} PHA=100:200`, bytes: events, options: Object.assign({ filter: "PHA=100:200" }, o.options) })),
    [
      { name: "synthetic default", bytes: synthetic, options: {} },
      { name: "synthetic filtered", bytes: synthetic, options: { bin: 2, xdim: 8, ydim: 8, xcen: 4, ycen: 4, filter: "PHA=100:200", columns: "X Y" } }
    ]
  );

module.exports = { TABLE_CASES, FILTERS };
