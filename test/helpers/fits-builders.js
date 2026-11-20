function fitCard(line) {
  const card = String(line || "").slice(0, 80);
  return card + " ".repeat(80 - card.length);
}

function fitLogicalCard(key, value) {
  const rhs = value ? "T" : "F";
  return fitCard(`${String(key).padEnd(8, " ")}= ${rhs.toString().padStart(20, " ")}`);
}

function fitIntCard(key, value) {
  return fitCard(`${String(key).padEnd(8, " ")}= ${String(value).padStart(20, " ")}`);
}

function fitStringCard(key, value) {
  const text = `'${String(value).replace(/'/g, "''")}'`;
  return fitCard(`${String(key).padEnd(8, " ")}= ${text.padStart(20, " ")}`);
}

function buildHeader(cards) {
  const all = cards.concat([fitCard("END")]).join("");
  const padded = all + " ".repeat((2880 - (all.length % 2880)) % 2880);
  return Buffer.from(padded, "ascii");
}

function makeSyntheticTableFITS() {
  const primaryHeader = buildHeader([
    fitLogicalCard("SIMPLE", true),
    fitIntCard("BITPIX", 8),
    fitIntCard("NAXIS", 0),
    fitLogicalCard("EXTEND", true)
  ]);

  const tableHeader = buildHeader([
    fitStringCard("XTENSION", "BINTABLE"),
    fitIntCard("BITPIX", 8),
    fitIntCard("NAXIS", 2),
    fitIntCard("NAXIS1", 12),
    fitIntCard("NAXIS2", 4),
    fitIntCard("PCOUNT", 0),
    fitIntCard("GCOUNT", 1),
    fitIntCard("TFIELDS", 3),
    fitStringCard("EXTNAME", "EVENTS"),
    fitStringCard("TTYPE1", "X"),
    fitStringCard("TFORM1", "1E"),
    fitIntCard("TLMIN1", 1),
    fitIntCard("TLMAX1", 8),
    fitStringCard("TTYPE2", "Y"),
    fitStringCard("TFORM2", "1E"),
    fitIntCard("TLMIN2", 1),
    fitIntCard("TLMAX2", 8),
    fitStringCard("TTYPE3", "PHA"),
    fitStringCard("TFORM3", "1J")
  ]);

  const rows = [
    { x: 2, y: 2, pha: 50 },
    { x: 4, y: 4, pha: 120 },
    { x: 6, y: 6, pha: 180 },
    { x: 7, y: 7, pha: 300 }
  ];
  const rowWidth = 12;
  const tableData = Buffer.alloc(rows.length * rowWidth);
  for (let i = 0; i < rows.length; i += 1) {
    const offset = i * rowWidth;
    tableData.writeFloatBE(rows[i].x, offset);
    tableData.writeFloatBE(rows[i].y, offset + 4);
    tableData.writeInt32BE(rows[i].pha, offset + 8);
  }
  const tableDataPadded = Buffer.concat([tableData, Buffer.alloc((2880 - (tableData.length % 2880)) % 2880)]);

  return Buffer.concat([primaryHeader, tableHeader, tableDataPadded]);
}

function makeSyntheticImageFITS(width, height) {
  const imageHeader = buildHeader([
    fitLogicalCard("SIMPLE", true),
    fitIntCard("BITPIX", -32),
    fitIntCard("NAXIS", 2),
    fitIntCard("NAXIS1", width),
    fitIntCard("NAXIS2", height),
    fitLogicalCard("EXTEND", true)
  ]);

  const pixelCount = width * height;
  const imageData = Buffer.alloc(pixelCount * 4);
  for (let i = 0; i < pixelCount; i += 1) {
    imageData.writeFloatBE(i + 1, i * 4);
  }
  const imageDataPadded = Buffer.concat([imageData, Buffer.alloc((2880 - (imageData.length % 2880)) % 2880)]);

  return Buffer.concat([imageHeader, imageDataPadded]);
}

// Pixel indexes set to BLANK in makeBlankI16FITS(), all far from the star.
const BLANK_I16_INDEXES = [0, 5 * 64 + 7, 20 * 64 + 50, 63 * 64 + 63];

// 64x64 BITPIX = 16 image with BLANK = -32768: a pedestal of 1000, a ramp so
// that zscale has something to fit, one Gaussian star at (40.3, 24.6) with
// sigma 1.8 px, and BLANK_I16_INDEXES set to the BLANK value.
function makeBlankI16FITS() {
  const width = 64;
  const height = 64;
  const header = buildHeader([
    fitLogicalCard("SIMPLE", true),
    fitIntCard("BITPIX", 16),
    fitIntCard("NAXIS", 2),
    fitIntCard("NAXIS1", width),
    fitIntCard("NAXIS2", height),
    fitIntCard("BLANK", -32768),
    fitStringCard("OBJECT", "fixi BLANK fixture")
  ]);

  const data = Buffer.alloc(width * height * 2);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const dx = x - 40.3;
      const dy = y - 24.6;
      const star = 3000 * Math.exp(-(dx * dx + dy * dy) / (2 * 1.8 * 1.8));
      const value = Math.round(1000 + ((x * 7 + y * 13) % 17) + star);
      data.writeInt16BE(value, (y * width + x) * 2);
    }
  }
  for (const index of BLANK_I16_INDEXES) {
    data.writeInt16BE(-32768, index * 2);
  }
  const padded = Buffer.concat([data, Buffer.alloc((2880 - (data.length % 2880)) % 2880)]);
  return Buffer.concat([header, padded]);
}

// 40 x 30 x 5 BITPIX = 16 cube, BZERO 32768: plane k holds
// 1000 + 100 k + x + 40 y, so every pixel says where it comes from. TAN WCS
// on the first two axes for the sub-image WCS tests.
function makeCubeFITS() {
  const [w, h, d] = [40, 30, 5];
  const header = buildHeader([
    fitLogicalCard("SIMPLE", true),
    fitIntCard("BITPIX", 16),
    fitIntCard("NAXIS", 3),
    fitIntCard("NAXIS1", w),
    fitIntCard("NAXIS2", h),
    fitIntCard("NAXIS3", d),
    fitIntCard("BZERO", 32768),
    fitStringCard("CTYPE1", "RA---TAN"),
    fitStringCard("CTYPE2", "DEC--TAN"),
    fitIntCard("CRVAL1", "150.5"),
    fitIntCard("CRVAL2", "-30.25"),
    fitIntCard("CRPIX1", "20.5"),
    fitIntCard("CRPIX2", "15.5"),
    fitIntCard("CD1_1", "-0.0002"),
    fitIntCard("CD1_2", "0.00001"),
    fitIntCard("CD2_1", "0.00002"),
    fitIntCard("CD2_2", "0.0002"),
    fitStringCard("OBJECT", "fixi cube fixture")
  ]);
  const data = Buffer.alloc(w * h * d * 2);
  for (let k = 0; k < d; k += 1) {
    for (let y = 0; y < h; y += 1) {
      for (let x = 0; x < w; x += 1) {
        data.writeInt16BE(1000 + 100 * k + x + 40 * y - 32768, ((k * h + y) * w + x) * 2);
      }
    }
  }
  const padded = Buffer.concat([data, Buffer.alloc((2880 - (data.length % 2880)) % 2880)]);
  return Buffer.concat([header, padded]);
}

function sumInt32Array(values) {
  let total = 0;
  for (let i = 0; i < values.length; i += 1) {
    total += values[i];
  }
  return total;
}

function makeSimpleWcsHeaderText() {
  return [
    fitCard("SIMPLE  =                    T"),
    fitCard("BITPIX  =                    8"),
    fitCard("NAXIS   =                    2"),
    fitCard("NAXIS1  =                  100"),
    fitCard("NAXIS2  =                  100"),
    fitCard("CTYPE1  = 'RA---TAN'"),
    fitCard("CTYPE2  = 'DEC--TAN'"),
    fitCard("CRVAL1  =                180.0"),
    fitCard("CRVAL2  =                 45.0"),
    fitCard("CRPIX1  =                 50.0"),
    fitCard("CRPIX2  =                 50.0"),
    fitCard("CD1_1   =      -0.0002777778"),
    fitCard("CD1_2   =                 0.0"),
    fitCard("CD2_1   =                 0.0"),
    fitCard("CD2_2   =       0.0002777778"),
    fitCard("RADECSYS= 'FK5'"),
    fitCard("END")
  ].join("\n");
}

// Raw colour frame (spec 10): a 64 x 48 RGGB mosaic, unsigned 16-bit
// (BZERO 32768), sampling three linear planes, so that bilinear debayering
// gives them back exactly away from the borders.
const BAYER_W = 64;
const BAYER_H = 48;
function bayerPlanes(x, y) {
  return [1000 + 10 * x, 2000 + 5 * y, 3000 + 3 * x + 2 * y];
}
function makeBayerFITS() {
  const header = buildHeader([
    fitLogicalCard("SIMPLE", true),
    fitIntCard("BITPIX", 16),
    fitIntCard("NAXIS", 2),
    fitIntCard("NAXIS1", BAYER_W),
    fitIntCard("NAXIS2", BAYER_H),
    fitIntCard("BZERO", 32768),
    fitIntCard("BSCALE", 1),
    fitStringCard("BAYERPAT", "RGGB"),
    fitIntCard("XBAYROFF", 0),
    fitIntCard("YBAYROFF", 0),
    fitStringCard("ROWORDER", "BOTTOM-UP"),
    fitStringCard("CTYPE1", "RA---TAN"),
    fitStringCard("CTYPE2", "DEC--TAN"),
    fitIntCard("CRPIX1", 32),
    fitIntCard("CRPIX2", 24),
    fitCard("CDELT1  =              -0.0005"),
    fitCard("CDELT2  =               0.0005"),
    fitCard("CRVAL1  =                300.0"),
    fitCard("CRVAL2  =                 22.7")
  ]);
  const cell = [0, 1, 1, 2]; // RGGB: (0,0) R, (1,0) G, (0,1) G, (1,1) B
  const data = Buffer.alloc(BAYER_W * BAYER_H * 2);
  for (let y = 0; y < BAYER_H; y += 1) {
    for (let x = 0; x < BAYER_W; x += 1) {
      const value = bayerPlanes(x, y)[cell[(x % 2) + 2 * (y % 2)]];
      data.writeInt16BE(value - 32768, 2 * (y * BAYER_W + x));
    }
  }
  const padding = Buffer.alloc((2880 - (data.length % 2880)) % 2880);
  return Buffer.concat([header, data, padding]);
}

// A W x H RGB XISF image (UInt16, planar): channel c holds 1000 * (c + 1) + x + 10 * y.
function makeRgbXisf(w = 6, h = 4) {
  const data = Buffer.alloc(w * h * 3 * 2);
  for (let c = 0; c < 3; c += 1) {
    for (let y = 0; y < h; y += 1) {
      for (let x = 0; x < w; x += 1) {
        data.writeUInt16LE(1000 * (c + 1) + x + 10 * y, 2 * (c * w * h + y * w + x));
      }
    }
  }
  const xml = (offset) =>
    '<?xml version="1.0" encoding="UTF-8"?><xisf version="1.0" xmlns="http://www.pixinsight.com/xisf">' +
    `<Image geometry="${w}:${h}:3" sampleFormat="UInt16" colorSpace="RGB" location="attachment:${String(offset).padStart(8, "0")}:${data.length}">` +
    '<FITSKeyword name="OBJECT" value="\'RGB TEST\'" comment=""/></Image></xisf>';
  const headerLength = Buffer.byteLength(xml(0));
  const offset = 16 + headerLength;
  const head = Buffer.alloc(16);
  head.write("XISF0100", 0, "ascii");
  head.writeUInt32LE(headerLength, 8);
  return Buffer.concat([head, Buffer.from(xml(offset), "utf8"), data]);
}

module.exports = {
  makeRgbXisf,
  BAYER_W,
  BAYER_H,
  bayerPlanes,
  makeBayerFITS,
  BLANK_I16_INDEXES,
  makeCubeFITS,
  makeBlankI16FITS,
  makeSimpleWcsHeaderText,
  makeSyntheticImageFITS,
  makeSyntheticTableFITS,
  sumInt32Array
};
