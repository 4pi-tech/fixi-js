declare const require: any;
declare const module: any;
declare const process: any;

type FixiComplianceMode = "strict" | "compat";

interface FixiInitOptions {
  baseURL?: string;
  wasmGlueURL?: string;
  wasmURL?: string;
  fitsCompliance?: FixiComplianceMode;
}

interface FixiRequestOptions {
  extension?: number | string;
  extnum?: number | string;
  extname?: string;
  filter?: string;
  bin?: number | string;
  [key: string]: any;
}

interface FixiHduSummary {
  index: number;
  kind: string;
  bitpix: number | null;
  naxis: number | null;
  axes: number[];
  extname: string | null;
  dataOffset: number;
  dataLength: number;
  cardCount: number;
  /** Tile compression, for kind "compressed-image" (fpack, *.fits.fz). */
  compression?: FixiCompression;
}

interface FixiCompression {
  type: string;
  tile: number[];
  quantize: string | null;
}

interface FixiFitsSummary {
  api_version: string;
  hdus: FixiHduSummary[];
}

interface FixiImageResult {
  index: number;
  extname: string | null;
  bitpix: number;
  naxis: number;
  axes: number[];
  header: Record<string, any>;
  cards: string[];
  image: number[] | Float32Array;
  /** Minimum over finite pixels; NaN when the image has no finite pixel. */
  dmin: number;
  /** Maximum over finite pixels; NaN when the image has no finite pixel. */
  dmax: number;
  /** Pixels turned into NaN because they matched the BLANK keyword. */
  blankCount: number;
  /** All NaN pixels in `image`, including those counted in `blankCount`. */
  nanCount: number;
  /** Non-fatal anomalies met while decoding. */
  warnings: FixiWarning[];
  /** For an image read from a tile-compressed HDU. */
  compression?: FixiCompression;
  /** Header of the compressed table (`header` is the image's). */
  compressedHeader?: Record<string, any>;
  /** Raw colour frame: its colour filter array (spec 10). */
  cfa?: FixiCfa;
  /** "rgb" when debayered: `image` holds the R, G and B planes in turn. */
  color?: "rgb";
}

interface FixiWarning {
  code: string;
  message: string;
}

interface FixiTableBinningResult {
  image: Int32Array;
  dmin: number;
  dmax: number;
  axis: number[];
  bitpix: number;
  naxis: number;
  head: Record<string, any>;
  cards: string[];
  table: any;
}

interface FixiCacheEntry {
  source: any;
  sourceName: string;
  bytes: Uint8Array;
  summary: FixiFitsSummary;
  compression: string;
  vfile?: string;
  /** Parsed documents kept in WASM memory, one per compliance mode used. */
  documents: { strict?: FixiWasmRuntime.WasmDocument; compat?: FixiWasmRuntime.WasmDocument };
}

type FixiTypedArray =
  | Uint8Array
  | Int8Array
  | Int16Array
  | Uint16Array
  | Int32Array
  | Uint32Array
  | BigInt64Array
  | BigUint64Array
  | Float32Array
  | Float64Array;

/** Pixel representation for `Fixi.readImage` (spec 3). */
type FixiOutputType = "f32" | "f64" | "native";

/** Debayering of raw colour frames (spec 10); "none" keeps the mosaic. */
type FixiDebayer = "bilinear" | "superpixel" | "none";

/** A 2 x 2 Bayer pattern, named from the first pixel of the cell. */
type FixiCfaPatternName = "RGGB" | "BGGR" | "GRBG" | "GBRG";

/** The colour filter array of a raw colour frame (spec 10). */
interface FixiCfa {
  /** As written (BAYERPAT, XISF ColorFilterArray, or the override). */
  pattern: FixiCfaPatternName;
  /** Of the cell starting at the first stored pixel, offsets folded in. */
  effective: FixiCfaPatternName;
  xOffset: number;
  yOffset: number;
  /** ROWORDER as written; reported only, never applied. */
  rowOrder: string | null;
  source: "header" | "xisf" | "override";
}

interface FixiReadImageOptions extends FixiInitOptions {
  /**
   * "f32" (default): physical values, BLANK -> NaN, as JS9 receives them.
   * "f64": physical values in double precision.
   * "native": stored values in their own type (Uint16Array for the unsigned
   * 16-bit convention, BigInt64Array for BITPIX 64, ...), unscaled, BLANK
   * untouched; `scaling` says what is left to apply.
   */
  output?: FixiOutputType;
  /**
   * Read only this box (spec 7): 0-based, `end` exclusive, FITS axis order
   * (NAXIS1 first). Axes not listed are read whole; an `end` of null means
   * "to the end of the axis". Only the needed bytes, or tiles of a
   * compressed image, are decoded.
   */
  region?: { start: number[]; end: Array<number | null> };
  /** Keep every n-th pixel along each axis (nearest sample). */
  stride?: number[];
  /**
   * A preview at most this many pixels on its longer side (same stride on
   * both axes, plane 0 of a cube). Not combined with region / stride.
   */
  thumbnail?: number;
  /**
   * Debayer a raw colour frame (one with a CFA) into three planes, R, G, B:
   * `shape` becomes [w, h, 3] ("bilinear") or [w/2, h/2, 3] ("superpixel").
   * Frames without CFA are read as usual. Needs "f32" / "f64" output; not
   * combined with stride or thumbnail.
   */
  debayer?: FixiDebayer;
  /** Use this pattern instead of the file's. */
  cfaPattern?: FixiCfaPatternName;
  /**
   * For a channel of an RGB XISF image (one HDU per channel), read the whole
   * image instead: `shape` [w, h, 3], `color` "rgb".
   */
  combineRgb?: boolean;
}

interface FixiScaling {
  bzero: number;
  bscale: number;
  blank: number | null;
}

/** Result of `Fixi.readImage`. */
interface FixiTypedImage {
  index: number;
  extname: string | null;
  dtype: string;
  data: FixiTypedArray;
  /** Axis lengths, NAXIS1 first. */
  shape: number[];
  naxis: number;
  bitpix: number;
  header: Record<string, any>;
  cards: string[];
  /** Native output only: scaling left to apply (null when there is none). */
  scaling?: FixiScaling | null;
  /** Over finite, defined pixels; NaN when there is none. */
  min: number;
  max: number;
  nanCount: number;
  blankCount: number;
  warnings: FixiWarning[];
  compression?: FixiCompression;
  /** Raw colour frame: its colour filter array, debayered or not. */
  cfa?: FixiCfa;
  /** "rgb" for a colour image (debayered, or RGB XISF read whole): `data`
   * holds the R, G and B planes in turn. */
  color?: "rgb";
}

/** A column of `Fixi.readTable`. */
interface FixiColumnInfo {
  name: string;
  /** Field number, from 1. */
  index: number;
  tform: string;
  code: string;
  element: string | null;
  repeat: number;
  dims: number[] | null;
  unit: string | null;
  tscal: number;
  tzero: number;
  /** TNULLn of an integer column (a decimal string: it may exceed 2^53). */
  tnull: string | null;
  tnullText: string | null;
  variableLength: boolean;
  offset: number;
  width: number;
  min: number | null;
  max: number | null;
}

/** One HDU of `Fixi.writeFITS`. A `Fixi.readImage` result is one too. */
interface FixiWriteHdu {
  /**
   * Header: cards (`Fixi.getHeader`'s shape, `value` may be a bigint),
   * 80-character card lines, or a flat `{ KEYWORD: value }` object
   * (`HISTORY__n` / `COMMENT__n` become commentary cards). Structural and
   * encoding keywords (BITPIX, NAXISn, BZERO, BSCALE, BLANK, CHECKSUM...)
   * are set by the writer.
   */
  header?: FixiHeaderCard[] | Array<Partial<FixiHeaderCard> & { keyword: string }> | string[] | Record<string, any>;
  /** Pixels, axis 1 fastest. Absent: an empty primary HDU (first HDU only). */
  data?: FixiTypedArray | number[];
  /** NAXIS1..n. Default: the header's NAXISn, else one axis. */
  shape?: number[];
  /** BITPIX to write; default from the array type (Uint16Array: 16 with BZERO 32768). */
  bitpix?: number;
  /**
   * BZERO / BSCALE of an integer BITPIX. Float data converted to it:
   * stored = round((value - bzero) / bscale). Integer data written with
   * their own BITPIX are stored values: only declared (as a "native" read
   * returns them). `blank` here is used when `blank` is not given.
   */
  scaling?: { bzero: number; bscale: number; blank?: number | null };
  /**
   * BLANK. Float data written to an integer BITPIX: the stored value NaN
   * pixels get (required if there are NaNs). Integer data: the value in the
   * data that marks undefined pixels.
   */
  blank?: number | bigint;
  /** Write CHECKSUM / DATASUM (default true). */
  checksum?: boolean;
}

interface FixiWriteOptions extends FixiInitOptions {
  /** Receives the writer's warnings (e.g. replaced structural keywords). */
  warnings?: FixiWarning[];
}

/** One card of `Fixi.getHeader`. */
/** A card a user may edit (spec 11): `Fixi.open(...).editableCards(hdu)`. */
interface FixiEditableCard extends FixiHeaderCard {
  /** What `FixiCardEdit.original` refers to. */
  position: number;
  /** The card's line(s) in the file. */
  raw: string[];
}

/**
 * One card of the header asked for: the full, ordered list of editable cards
 * goes to `editHeader`. `value: null` without `valueType` is a commentary
 * card (`HISTORY`, `COMMENT`, blank); `valueType` gives the FITS type (else
 * the JSON type decides: a whole number becomes an integer).
 */
interface FixiCardEdit {
  keyword: string;
  value: boolean | number | string | [number, number] | null;
  valueType?: FixiHeaderCard["valueType"];
  comment?: string | null;
  /** The editable card it comes from; unchanged, it keeps its line(s) byte for byte. */
  original?: number | null;
}

interface FixiHeaderEditOptions {
  /** "keep" (default: recomputed when the HDU had them), "always", "remove". */
  checksum?: "keep" | "always" | "remove";
}

/** The edited file: concatenate the parts (`Fixi.editedBlob` does). */
interface FixiHeaderEdit {
  /** The new header (Uint8Array) and byte ranges of the original file. */
  parts: Array<Uint8Array | { start: number; end: number }>;
  length: number;
  /** The new header's cards. */
  cards: FixiHeaderCard[];
  warnings: FixiWarning[];
}

interface FixiHeaderCard {
  /** `NAXIS1`, `ESO DET CHIP NAME` (HIERARCH), `HISTORY`, `""` for a blank keyword. */
  keyword: string;
  kind: "value" | "commentary" | "hierarch";
  /**
   * The value: boolean, number, string (also the exact text of an integer
   * beyond 64 bits), `[re, im]` for a complex value; `null` for an undefined
   * value and for commentary cards.
   */
  value: boolean | number | string | [number, number] | null;
  valueType: "logical" | "integer" | "biginteger" | "real" | "complex" | "string" | "undefined" | null;
  /** The comment, or the text of a commentary card. */
  comment: string | null;
}

/** Result of `Fixi.readTable`. */
interface FixiTableInfo {
  hdu: number;
  kind: "binary" | "ascii";
  nrows: number;
  rowWidth: number;
  columns: FixiColumnInfo[];
  warnings: FixiWarning[];
}

interface FixiReadColumnOptions extends FixiInitOptions {
  /** First row, from 0 (default 0). */
  start?: number;
  /** One past the last row (default: all rows). */
  end?: number;
  /** Apply TSCALn / TZEROn (default true): see the Rust ColumnReadOptions. */
  scaling?: boolean;
}

/** Options of `Fixi.selectRows` (spec 14). */
interface FixiSelectRowsOptions extends FixiInitOptions {
  /**
   * Row filter, in the binning filter's language: `PHA > 100 && FLAG`,
   * `X=4000:4200`, arithmetic, comparisons, `abs()`, `log10()`…
   */
  filter?: string;
  /** Column to sort on: name (case-insensitive) or field number from 1. */
  sort?: string | number;
  /** Largest first (NaN and blank strings stay last). */
  descending?: boolean;
}

/** Result of `Fixi.readColumn`. */
interface FixiColumn {
  column: string;
  /** uint8, int16, ..., float64, complex64, complex128, bit, bool, string, varlen. */
  dtype: string;
  /** Values (typed array for numbers; complex as interleaved pairs). */
  data: FixiTypedArray | Array<any>;
  start: number;
  end: number;
}

