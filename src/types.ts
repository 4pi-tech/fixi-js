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
}

interface FixiWarning {
  code: string;
  message: string;
}

interface FixiParsedHdu {
  index: number;
  cards: string[];
  head: Record<string, any>;
  dataOffset: number;
  dataLength: number;
  bitpix: number | null;
  naxis: number | null;
  axis: number[];
  extname: string | null;
  xtension: string | null;
  isImage: boolean;
  /** BINTABLE with ZIMAGE = T: an image, never a table to bin. */
  isCompressedImage?: boolean;
}

interface FixiTableColumn {
  name: string;
  index: number;
  format: string;
  code: string;
  type: string;
  size: number;
  repeat: number;
  width: number;
  offset: number;
  unit: any;
  disp: any;
  zero: any;
  scale: any;
  min: number | null;
  max: number | null;
}

interface FixiTableLayout {
  hduIndex: number;
  head: Record<string, any>;
  cards: string[];
  rowWidth: number;
  rowCount: number;
  columns: FixiTableColumn[];
  byName: Record<string, FixiTableColumn>;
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
  parsedHdus: FixiParsedHdu[];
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
}

