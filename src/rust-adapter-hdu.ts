namespace FixiRustAdapterHdu {
  function parseExtList(extlist: any): string[] {
    if (extlist === undefined || extlist === null) {
      return [];
    }
    return String(extlist)
      .split(/[,\s]+/)
      .map((name) => name.trim().toLowerCase())
      .filter((name) => !!name);
  }

  function summaryHduByIndex(cache: FixiCacheEntry, index: number): FixiHduSummary | null {
    const hdus = (cache.summary && cache.summary.hdus) || [];
    for (let i = 0; i < hdus.length; i += 1) {
      if (hdus[i].index === index) {
        return hdus[i];
      }
    }
    return null;
  }

  function findTableByExtList(cache: FixiCacheEntry, extList: string[]): FixiHduSummary | null {
    if (!extList.length) {
      return null;
    }
    const hdus = (cache.summary && cache.summary.hdus) || [];
    for (let i = 0; i < hdus.length; i += 1) {
      const hdu = hdus[i];
      if (!FixiFitsTable.isTableHdu(hdu)) {
        continue;
      }
      const name = String(hdu.extname || "").trim().toLowerCase();
      if (name && extList.indexOf(name) >= 0) {
        return hdu;
      }
    }
    return null;
  }

  function firstTableHdu(cache: FixiCacheEntry): FixiHduSummary | null {
    const hdus = (cache.summary && cache.summary.hdus) || [];
    for (let i = 0; i < hdus.length; i += 1) {
      if (FixiFitsTable.isTableHdu(hdus[i])) {
        return hdus[i];
      }
    }
    return null;
  }

  function resolveHduIndex(cache: FixiCacheEntry, options: FixiRequestOptions, adapterOptions: any): number {
    const summary = cache.summary || { hdus: [] as FixiHduSummary[] };
    const hdus = summary.hdus || [];
    if (!hdus.length) {
      throw new Error("FITS file does not contain any HDUs");
    }

    const extname = String(options.extname || "").trim();
    if (extname) {
      const wanted = extname.toLowerCase();
      const matchByName = hdus.find((hdu) => (hdu.extname || "").toLowerCase() === wanted);
      if (matchByName) {
        return matchByName.index;
      }
    }

    let extnum = FixiRustAdapterShared.toNumberMaybe(options.extnum);
    if (extnum === null) {
      if (typeof options.extension === "number") {
        extnum = options.extension;
      } else if (typeof options.extension === "string" && /^[+-]?\d+$/.test(options.extension.trim())) {
        extnum = Number(options.extension.trim());
      }
    }

    if (extnum !== null) {
      if (extnum >= 0 && extnum < hdus.length) {
        return extnum;
      }
      if (extnum > 0 && extnum - 1 < hdus.length) {
        return extnum - 1;
      }
      throw new Error(`requested extension index is out of range: ${extnum}`);
    }

    const extList = parseExtList(options.extlist || (adapterOptions && adapterOptions.extlist));
    const wantsTable =
      !!String(options.filter || "").trim() ||
      !!String(options.columns || "").trim() ||
      String(options.imtab || "").toLowerCase() === "table";

    if (wantsTable) {
      const tableFromExtList = findTableByExtList(cache, extList);
      if (tableFromExtList) {
        return tableFromExtList.index;
      }
      const tableAny = firstTableHdu(cache);
      if (tableAny) {
        return tableAny.index;
      }
    }

    // fpack output has an empty primary HDU and the image in HDU 1.
    const imageHdu = hdus.find((hdu) => hdu.kind === "image" || hdu.kind === "compressed-image");
    if (imageHdu) {
      return imageHdu.index;
    }

    const tableByExtList = findTableByExtList(cache, extList);
    if (tableByExtList) {
      return tableByExtList.index;
    }

    const tableHdu = firstTableHdu(cache);
    if (tableHdu) {
      return tableHdu.index;
    }

    return hdus[0].index;
  }

  function normalizeHeader(input: any): Record<string, any> {
    if (typeof input === "string") {
      try {
        const parsed = JSON.parse(input);
        if (parsed && typeof parsed === "object") {
          return parsed;
        }
      } catch (_error) {
        return {};
      }
      return {};
    }

    if (!input || typeof input !== "object") {
      return {};
    }

    return Object.assign({}, input);
  }

  async function extractImage(
    cache: FixiCacheEntry,
    hduIndex: number,
    strict: boolean,
    read?: FixiReadImageOptions
  ): Promise<FixiImageResult> {
    await FixiWasmRuntime.init();
    const extracted = FixiRustAdapterSource.getDocument(cache, strict).readImage(hduIndex, read);

    let meta: any;
    try {
      meta = JSON.parse(extracted.metaJson);
    } catch (_error) {
      throw new Error("unable to parse FITS image metadata JSON returned by Rust backend");
    }

    return {
      index: Number(meta.index),
      extname: meta.extname === null || meta.extname === undefined ? null : String(meta.extname),
      bitpix: Number(meta.bitpix),
      naxis: Number(meta.naxis),
      axes: Array.isArray(meta.axes) ? meta.axes.map((axis: any) => Number(axis)) : [],
      header: normalizeHeader(meta.header),
      cards: Array.isArray(meta.cards) ? meta.cards.map((card: any) => String(card)) : [],
      image: extracted.image,
      dmin: toNumberOrNaN(meta.dmin),
      dmax: toNumberOrNaN(meta.dmax),
      blankCount: Number(meta.blankCount) || 0,
      nanCount: Number(meta.nanCount) || 0,
      warnings: normalizeWarnings(meta.warnings),
      ...(meta.compression ? { compression: meta.compression } : {}),
      ...(meta.compressedHeader ? { compressedHeader: normalizeHeader(meta.compressedHeader) } : {}),
      ...(meta.cfa ? { cfa: meta.cfa as FixiCfa } : {}),
      ...(meta.color === "rgb" ? { color: "rgb" as const } : {})
    };
  }

  const DEBAYER_VALUES = ["bilinear", "superpixel", "none"];

  /**
   * How JS9 wants raw colour frames: the load's `debayer` option, else the
   * adapter's (configureForJS9), else "bilinear". A pattern override the same
   * way, through `cfaPattern`.
   */
  export function debayerRequest(request: any, adapterOptions: any): FixiReadImageOptions {
    const pick = (key: string) =>
      request && request[key] !== undefined && request[key] !== null && request[key] !== ""
        ? request[key]
        : adapterOptions && adapterOptions[key] !== undefined && adapterOptions[key] !== null
          ? adapterOptions[key]
          : undefined;
    const debayer = String(pick("debayer") ?? "bilinear").toLowerCase();
    if (DEBAYER_VALUES.indexOf(debayer) < 0) {
      throw new Error(`unknown debayer method '${debayer}' (bilinear, superpixel, none)`);
    }
    const out: FixiReadImageOptions = { debayer: debayer as FixiDebayer };
    // RGB XISF images as one colour image (default), not three HDUs.
    const combine = pick("combineRgb");
    out.combineRgb = combine === undefined ? true : combine !== false && combine !== "false";
    const pattern = pick("cfaPattern");
    if (pattern) {
      out.cfaPattern = String(pattern).trim().toUpperCase() as FixiCfaPatternName;
    }
    return out;
  }

  // JSON has no NaN: the Rust side writes null for "no finite value".
  // Number(null) would be 0, which is a real pixel value.
  function toNumberOrNaN(value: any): number {
    if (value === null || value === undefined) {
      return Number.NaN;
    }
    const n = Number(value);
    return Number.isFinite(n) ? n : Number.NaN;
  }

  function normalizeWarnings(input: any): FixiWarning[] {
    if (!Array.isArray(input)) {
      return [];
    }
    return input.map((warning: any) => ({
      code: String(warning && warning.code),
      message: String(warning && warning.message)
    }));
  }

  function buildJS9Hdu(cache: FixiCacheEntry, image: FixiImageResult, options: FixiRequestOptions): any {
    const fixi = FixiRustAdapterShared.rootFixi();
    const header = normalizeHeader(image.header);
    const axes = Array.isArray(image.axes) ? image.axes.slice() : [];
    while (axes.length < 2) {
      axes.push(1);
    }

    const axis = [0].concat(axes);
    const imageData = image.image instanceof Float32Array ? image.image : Float32Array.from(image.image as any);

    const fitsRef: any = {
      file: cache.source,
      vfile: cache.vfile,
      extnum: image.index,
      extname: image.extname || undefined,
      __fixiSource: cache.source,
      __fixiSummary: cache.summary,
      __fixiCompression: cache.compression
    };

    const hdu: any = {
      file: cache.sourceName,
      fits: fitsRef,
      bitpix: -32,
      naxis: axis.length - 1,
      axis,
      image: imageData,
      data: imageData,
      dmin: image.dmin,
      dmax: image.dmax,
      blankCount: image.blankCount,
      nanCount: image.nanCount,
      warnings: image.warnings,
      head: header,
      card: image.cards,
      ncard: image.cards.length,
      imtab: "image",
      bin: 1,
      x1: 1,
      y1: 1
    };
    if (image.cfa) {
      hdu.cfa = image.cfa;
    }
    if (image.color) {
      // `image` holds the R, G and B planes in turn; axis[3] is 3.
      hdu.color = image.color;
    }

    if (options && options.extname) {
      fitsRef.extname = String(options.extname);
    }
    if (options && options.extnum !== undefined && options.extnum !== null) {
      const extnum = Number(options.extnum);
      if (Number.isFinite(extnum)) {
        fitsRef.extnum = extnum;
      }
    }

    if (fixi && typeof fixi.validateHDU === "function") {
      fixi.validateHDU(hdu, fixi.COMPLIANCE_MODES.STRICT);
    }

    return hdu;
  }

  function buildJS9TableHdu(
    cache: FixiCacheEntry,
    parsed: FixiHduSummary,
    table: FixiTableBinningResult,
    options: FixiRequestOptions
  ): any {
    const fixi = FixiRustAdapterShared.rootFixi();
    const cards = Array.isArray(table.cards) ? table.cards.slice() : [];
    const head = normalizeHeader(table.head);
    const data = table.image instanceof Int32Array ? table.image : Int32Array.from(table.image as any);
    const axis = Array.isArray(table.axis) ? table.axis.slice() : [0, 1, 1];

    const fitsRef: any = {
      file: cache.source,
      vfile: cache.vfile,
      extnum: parsed.index,
      extname: parsed.extname || undefined,
      __fixiSource: cache.source,
      __fixiSummary: cache.summary,
      __fixiCompression: cache.compression
    };

    const hdu: any = {
      file: cache.sourceName,
      fits: fitsRef,
      bitpix: table.bitpix,
      naxis: table.naxis,
      axis,
      image: data,
      data,
      dmin: table.dmin,
      dmax: table.dmax,
      head,
      card: cards,
      ncard: cards.length,
      imtab: "table",
      table: table.table || {},
      bin: table.table && table.table.bin ? table.table.bin : 1,
      x1: 1,
      y1: 1
    };

    if (options && options.extname) {
      fitsRef.extname = String(options.extname);
    }
    if (options && options.extnum !== undefined && options.extnum !== null) {
      const extnum = Number(options.extnum);
      if (Number.isFinite(extnum)) {
        fitsRef.extnum = extnum;
      }
    }

    if (fixi && typeof fixi.validateHDU === "function") {
      fixi.validateHDU(hdu, fixi.COMPLIANCE_MODES.STRICT);
    }

    return hdu;
  }

  export async function resolveAndExtract(
    source: any,
    options: any,
    strict: boolean,
    adapter: any
  ): Promise<{ cache: FixiCacheEntry; hdu: any }> {
    const request = FixiRustAdapterShared.normalizeOptions(options);
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    const hduIndex = resolveHduIndex(cache, request, adapter && adapter.options ? adapter.options : null);
    const parsed = summaryHduByIndex(cache, hduIndex);

    let hdu: any;
    if (parsed && FixiFitsTable.isTableHdu(parsed)) {
      const document = FixiRustAdapterSource.getDocument(cache, strict);
      const table = FixiFitsTable.extractTableImage(document, hduIndex, request, adapter && adapter.options);
      hdu = buildJS9TableHdu(cache, parsed, table, request);
    } else {
      const read = debayerRequest(request, adapter && adapter.options ? adapter.options : null);
      const image = await extractImage(cache, hduIndex, strict, read);
      hdu = buildJS9Hdu(cache, image, request);
    }

    return { cache, hdu };
  }

  export async function extractFromSource(source: any, hduIndex: number, strict: boolean): Promise<any> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    const parsed = summaryHduByIndex(cache, hduIndex);
    if (parsed && FixiFitsTable.isTableHdu(parsed)) {
      const tableDefaults = {
        table: { xdim: 4096, ydim: 4096, bin: 1 },
        binMode: "s"
      };
      const document = FixiRustAdapterSource.getDocument(cache, strict);
      const table = FixiFitsTable.extractTableImage(document, hduIndex, { extnum: hduIndex }, tableDefaults);
      return buildJS9TableHdu(cache, parsed, table, { extnum: hduIndex });
    }
    const image = await extractImage(cache, hduIndex, strict);
    return buildJS9Hdu(cache, image, { extnum: hduIndex });
  }

  /** Header cards of HDU `hduIndex`, in file order (spec 4). */
  export async function getHeader(source: any, hduIndex: number, strict: boolean): Promise<FixiHeaderCard[]> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return JSON.parse(FixiRustAdapterSource.getDocument(cache, strict).headerJson(Number(hduIndex))).cards;
  }

  /** What fixi_doc_select_rows takes, from `Fixi.selectRows`'s options. */
  export function selectRequest(options?: FixiSelectRowsOptions): any {
    const o = options || {};
    return {
      filter: typeof o.filter === "string" ? o.filter : "",
      sort: o.sort === undefined || o.sort === null ? "" : String(o.sort),
      descending: !!o.descending
    };
  }

  /** Rows of table HDU `hduIndex` passing a filter, sorted (spec 14). */
  export async function selectRows(source: any, hduIndex: number, strict: boolean, options?: FixiSelectRowsOptions): Promise<Uint32Array> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return FixiRustAdapterSource.getDocument(cache, strict).selectRows(Number(hduIndex), selectRequest(options));
  }

  /** Layout of table HDU `hduIndex` (spec 5). */
  export async function readTable(source: any, hduIndex: number, strict: boolean): Promise<FixiTableInfo> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return JSON.parse(FixiRustAdapterSource.getDocument(cache, strict).readTableJson(Number(hduIndex)));
  }

  const COLUMN_ARRAYS: Record<string, any> = {
    bit: Uint8Array,
    uint8: Uint8Array,
    int8: Int8Array,
    int16: Int16Array,
    uint16: Uint16Array,
    int32: Int32Array,
    uint32: Uint32Array,
    int64: BigInt64Array,
    uint64: BigUint64Array,
    float32: Float32Array,
    float64: Float64Array,
    complex64: Float32Array,
    complex128: Float64Array
  };

  /** A column of table HDU `hduIndex`, as a typed array or an array. */
  export async function readColumn(
    source: any,
    hduIndex: number,
    column: string | number,
    strict: boolean,
    options: FixiReadColumnOptions
  ): Promise<FixiColumn> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return columnFrom(FixiRustAdapterSource.getDocument(cache, strict), hduIndex, column, options);
  }

  /** One column of a table HDU of an open document. */
  export function columnFrom(
    document: FixiWasmRuntime.WasmDocument,
    hduIndex: number,
    column: string | number,
    options: FixiReadColumnOptions
  ): FixiColumn {
    const opts: any = { column };
    if (options && options.start !== undefined) opts.start = options.start;
    if (options && options.end !== undefined) opts.end = options.end;
    if (options && options.scaling !== undefined) opts.scaling = !!options.scaling;
    const { meta, bytes } = document.readColumn(Number(hduIndex), opts);
    const Ctor = COLUMN_ARRAYS[meta.dtype];
    const data = Ctor ? new Ctor(bytes.buffer, bytes.byteOffset, bytes.byteLength / Ctor.BYTES_PER_ELEMENT) : meta.values;
    return { column: meta.column, dtype: meta.dtype, data, start: meta.start, end: meta.end };
  }

  /**
   * Reads an image in the representation asked for (spec 3). `hduIndex`
   * null / undefined selects the first image HDU (compressed included).
   */
  export async function readTypedImage(
    source: any,
    hduIndex: number | null | undefined,
    strict: boolean,
    options: FixiReadImageOptions
  ): Promise<FixiTypedImage> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return typedImageFrom(FixiRustAdapterSource.getDocument(cache, strict), cache.summary, hduIndex, options);
  }

  /**
   * An image of an open document (`summary` picks the first image HDU when
   * `hduIndex` is null / undefined).
   */
  export function typedImageFrom(
    document: FixiWasmRuntime.WasmDocument,
    summary: FixiFitsSummary,
    hduIndex: number | null | undefined,
    options: FixiReadImageOptions
  ): FixiTypedImage {
    let index = hduIndex;
    if (index === null || index === undefined) {
      const first = (summary.hdus || []).find((hdu) => hdu.kind === "image" || hdu.kind === "compressed-image");
      if (!first) {
        throw new Error("the file holds no image HDU");
      }
      index = first.index;
    }
    const read = document.readImage(Number(index), options);
    let meta: any;
    try {
      meta = JSON.parse(read.metaJson);
    } catch (_error) {
      throw new Error("unable to parse image metadata JSON returned by Rust backend");
    }
    const result: FixiTypedImage = {
      index: Number(meta.index),
      extname: meta.extname === null || meta.extname === undefined ? null : String(meta.extname),
      dtype: String(meta.dtype),
      data: read.image,
      shape: Array.isArray(meta.axes) ? meta.axes.map((axis: any) => Number(axis)) : [],
      naxis: Number(meta.naxis),
      bitpix: Number(meta.bitpix),
      header: normalizeHeader(meta.header),
      cards: Array.isArray(meta.cards) ? meta.cards.map((card: any) => String(card)) : [],
      min: toNumberOrNaN(meta.dmin),
      max: toNumberOrNaN(meta.dmax),
      nanCount: Number(meta.nanCount) || 0,
      blankCount: Number(meta.blankCount) || 0,
      warnings: normalizeWarnings(meta.warnings)
    };
    if ("scaling" in meta) {
      result.scaling = meta.scaling
        ? {
            bzero: Number(meta.scaling.bzero),
            bscale: Number(meta.scaling.bscale),
            blank: meta.scaling.blank === null || meta.scaling.blank === undefined ? null : Number(meta.scaling.blank)
          }
        : null;
    }
    if (meta.compression) {
      result.compression = meta.compression;
    }
    if (meta.cfa) {
      result.cfa = meta.cfa as FixiCfa;
    }
    if (meta.color === "rgb") {
      result.color = "rgb";
    }
    return result;
  }
}

