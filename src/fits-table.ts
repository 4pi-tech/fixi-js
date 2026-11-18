namespace FixiFitsTable {
  const FITS_BLOCK_SIZE = 2880;
  const FITS_CARD_SIZE = 80;
  const VALID_IMAGE_BITPIX: Record<number, boolean> = {
    8: true,
    16: true,
    32: true,
    64: true,
    "-32": true,
    "-64": true
  };
  const TABLE_XTENSIONS: Record<string, boolean> = {
    BINTABLE: true,
    A3DTABLE: true,
    "3DTABLE": true
  };

  const TFORM_INFO: Record<string, { type: string; size: number }> = {
    L: { type: "UChar", size: 1 },
    X: { type: "BITS", size: 1 },
    B: { type: "UChar", size: 1 },
    I: { type: "Int16", size: 2 },
    J: { type: "Int32", size: 4 },
    K: { type: "Int64", size: 8 },
    A: { type: "Char", size: 1 },
    E: { type: "Float32", size: 4 },
    D: { type: "Float64", size: 8 },
    C: { type: "Complex64", size: 8 },
    M: { type: "Complex128", size: 16 },
    P: { type: "Pointer32", size: 8 },
    Q: { type: "Pointer64", size: 16 }
  };

  function toAscii(bytes: Uint8Array, start: number, len: number): string {
    const out: string[] = new Array(len);
    for (let i = 0; i < len; i += 1) {
      out[i] = String.fromCharCode(bytes[start + i]);
    }
    return out.join("");
  }

  function toFiniteNumber(value: any): number | null {
    if (value === undefined || value === null || value === "") {
      return null;
    }
    const n = Number(value);
    if (Number.isFinite(n)) {
      return n;
    }
    return null;
  }

  function toInteger(value: any): number | null {
    const n = toFiniteNumber(value);
    if (n === null) {
      return null;
    }
    return Math.trunc(n);
  }

  function toUpperTrim(value: any): string {
    return String(value || "").trim().toUpperCase();
  }

  function parseQuotedValue(raw: string): string {
    const text = String(raw || "");
    let i = 1;
    let out = "";
    while (i < text.length) {
      const c = text.charAt(i);
      if (c === "'") {
        if (text.charAt(i + 1) === "'") {
          out += "'";
          i += 2;
          continue;
        }
        break;
      }
      out += c;
      i += 1;
    }
    return out.trimEnd();
  }

  function splitValueAndComment(raw: string): string {
    const text = String(raw || "");
    const slash = text.indexOf("/");
    if (slash >= 0) {
      return text.slice(0, slash);
    }
    return text;
  }

  function parseCardValue(raw: string): any {
    const trimmed = String(raw || "").trimStart();
    if (!trimmed) {
      return undefined;
    }

    if (trimmed.charAt(0) === "'") {
      return parseQuotedValue(trimmed);
    }

    const valueRaw = splitValueAndComment(trimmed).trim();
    if (!valueRaw) {
      return undefined;
    }
    if (valueRaw === "T") {
      return true;
    }
    if (valueRaw === "F") {
      return false;
    }

    const asInt = Number.parseInt(valueRaw, 10);
    if (String(asInt) === valueRaw) {
      return asInt;
    }

    const normalized = valueRaw.replace(/[dD]/g, "E");
    const asFloat = Number(normalized);
    if (Number.isFinite(asFloat)) {
      return asFloat;
    }

    return valueRaw;
  }

  function headerPadLength(headerLength: number): number {
    return (FITS_BLOCK_SIZE - (headerLength % FITS_BLOCK_SIZE)) % FITS_BLOCK_SIZE;
  }

  function dataPadLength(dataLength: number): number {
    return (FITS_BLOCK_SIZE - (dataLength % FITS_BLOCK_SIZE)) % FITS_BLOCK_SIZE;
  }

  function safeProduct(values: number[]): number {
    let acc = 1;
    for (let i = 0; i < values.length; i += 1) {
      const v = values[i];
      if (!Number.isFinite(v) || v < 0) {
        return 0;
      }
      acc *= Math.trunc(v);
      if (!Number.isFinite(acc) || acc < 0) {
        throw new Error("FITS table/image size overflow");
      }
    }
    return acc;
  }

  export function parseFitsHdus(bytes: Uint8Array): FixiParsedHdu[] {
    if (!(bytes instanceof Uint8Array) || !bytes.length) {
      throw new Error("missing FITS bytes");
    }

    const hdus: FixiParsedHdu[] = [];
    let offset = 0;
    let index = 0;

    while (offset < bytes.length) {
      const start = offset;
      const cards: string[] = [];
      const head: Record<string, any> = {};
      let historyCount = 0;
      let commentCount = 0;
      let foundEnd = false;

      while (!foundEnd) {
        if (offset + FITS_CARD_SIZE > bytes.length) {
          throw new Error(`unexpected EOF while parsing FITS header in HDU ${index}`);
        }

        const card = toAscii(bytes, offset, FITS_CARD_SIZE);
        offset += FITS_CARD_SIZE;
        cards.push(card);

        const key = card.slice(0, 8).trim();
        if (!key) {
          continue;
        }
        if (key === "END") {
          foundEnd = true;
          break;
        }

        if (card.charAt(8) === "=" && card.charAt(9) === " ") {
          const value = parseCardValue(card.slice(10));
          if (value !== undefined) {
            head[key] = value;
          }
        } else if (key === "HISTORY") {
          head[`HISTORY__${historyCount}`] = card.slice(8).trim();
          historyCount += 1;
        } else if (key === "COMMENT") {
          head[`COMMENT__${commentCount}`] = card.slice(8).trim();
          commentCount += 1;
        }
      }

      const headerLength = offset - start;
      const headerPad = headerPadLength(headerLength);
      if (offset + headerPad > bytes.length) {
        throw new Error(`truncated FITS header padding in HDU ${index}`);
      }
      offset += headerPad;

      const bitpix = toInteger(head.BITPIX);
      const naxis = toInteger(head.NAXIS);
      const axis: number[] = [0];
      const naxisCount = Math.max(0, naxis || 0);
      for (let i = 1; i <= naxisCount; i += 1) {
        axis[i] = Math.max(0, toInteger(head[`NAXIS${i}`]) || 0);
      }

      const pcount = Math.max(0, toInteger(head.PCOUNT) || 0);
      const gcount = Math.max(1, toInteger(head.GCOUNT) || 1);
      const bytesPerPixel = bitpix === null ? 0 : Math.abs(bitpix) / 8;

      let dataLength = 0;
      if (naxisCount > 0 && bytesPerPixel > 0) {
        const dims = axis.slice(1);
        dataLength = safeProduct(dims) * bytesPerPixel;
      }
      dataLength = (dataLength + pcount) * gcount;
      if (!Number.isFinite(dataLength) || dataLength < 0) {
        throw new Error(`invalid FITS data length in HDU ${index}`);
      }

      const dataOffset = offset;
      if (dataOffset + dataLength > bytes.length) {
        throw new Error(`truncated FITS payload in HDU ${index}`);
      }

      const nextOffset = dataOffset + dataLength + dataPadLength(dataLength);
      if (nextOffset > bytes.length) {
        throw new Error(`truncated FITS data padding in HDU ${index}`);
      }

      const xtension = toUpperTrim(head.XTENSION);
      const extnameRaw = head.EXTNAME;
      const extname = extnameRaw === undefined || extnameRaw === null ? null : String(extnameRaw).trim();
      // Tile-compressed images (fpack) are BINTABLEs with ZIMAGE = T.
      const isCompressedImage = xtension === "BINTABLE" && head.ZIMAGE === true;
      const isImage =
        isCompressedImage ||
        (!!VALID_IMAGE_BITPIX[bitpix as any] && naxisCount > 0 && (index === 0 || xtension === "IMAGE"));

      hdus.push({
        index,
        cards,
        head,
        dataOffset,
        dataLength,
        bitpix,
        naxis,
        axis,
        extname,
        xtension: xtension || null,
        isImage,
        isCompressedImage
      });

      offset = nextOffset;
      index += 1;
    }

    if (!hdus.length) {
      throw new Error("no FITS HDUs found");
    }

    return hdus;
  }

  export function isTableHdu(hdu: FixiParsedHdu): boolean {
    if (!hdu || hdu.isCompressedImage) {
      return false;
    }
    return !!TABLE_XTENSIONS[toUpperTrim(hdu.xtension)];
  }

  function parseTform(formatRaw: string): { repeat: number; code: string } | null {
    const text = String(formatRaw || "").trim().toUpperCase();
    const match = text.match(/^([0-9]*)([A-Z])(?:\([^\)]*\))?/);
    if (!match) {
      return null;
    }
    const repeatText = match[1];
    const repeat = repeatText ? Math.max(1, Number.parseInt(repeatText, 10)) : 1;
    return { repeat, code: match[2] };
  }

  function isNumericColumn(column: FixiTableColumn): boolean {
    if (!column) {
      return false;
    }
    return ["L", "X", "B", "I", "J", "K", "A", "E", "D"].indexOf(column.code) >= 0;
  }

  export function resolveTableLayout(hdu: FixiParsedHdu): FixiTableLayout {
    if (!hdu) {
      throw new Error("missing table HDU");
    }
    if (!isTableHdu(hdu)) {
      throw new Error(`HDU ${hdu.index} is not a FITS table extension`);
    }

    const rowWidth = Math.max(0, toInteger(hdu.head.NAXIS1) || 0);
    const rowCount = Math.max(0, toInteger(hdu.head.NAXIS2) || 0);
    const tfields = Math.max(0, toInteger(hdu.head.TFIELDS) || 0);
    let offset = 0;

    const columns: FixiTableColumn[] = [];
    const byName: Record<string, FixiTableColumn> = {};

    for (let i = 1; i <= tfields; i += 1) {
      const format = String(hdu.head[`TFORM${i}`] || "").trim();
      const parsed = parseTform(format);
      if (!parsed) {
        continue;
      }

      const code = parsed.code;
      const info = TFORM_INFO[code];
      const size = info ? info.size : 1;
      const width = parsed.repeat * size;
      const type = info ? info.type : "Unknown";
      const nameRaw = hdu.head[`TTYPE${i}`];
      const name = String(nameRaw || `COL${i}`).trim() || `COL${i}`;
      const min =
        toFiniteNumber(hdu.head[`TDMIN${i}`]) !== null
          ? toFiniteNumber(hdu.head[`TDMIN${i}`])
          : toFiniteNumber(hdu.head[`TLMIN${i}`]);
      const max =
        toFiniteNumber(hdu.head[`TDMAX${i}`]) !== null
          ? toFiniteNumber(hdu.head[`TDMAX${i}`])
          : toFiniteNumber(hdu.head[`TLMAX${i}`]);

      const column: FixiTableColumn = {
        name,
        index: i,
        format,
        code,
        type,
        size,
        repeat: parsed.repeat,
        width,
        offset,
        unit: hdu.head[`TUNIT${i}`],
        disp: hdu.head[`TDISP${i}`],
        zero: hdu.head[`TZERO${i}`],
        scale: hdu.head[`TSCAL${i}`],
        min: min === null ? null : min,
        max: max === null ? null : max
      };

      columns.push(column);
      byName[name] = column;
      if (!byName[name.toUpperCase()]) {
        byName[name.toUpperCase()] = column;
      }
      if (!byName[name.toLowerCase()]) {
        byName[name.toLowerCase()] = column;
      }

      offset += width;
    }

    return {
      hduIndex: hdu.index,
      head: Object.assign({}, hdu.head),
      cards: hdu.cards.slice(),
      rowWidth: rowWidth > 0 ? rowWidth : offset,
      rowCount,
      columns,
      byName
    };
  }

  export function readInt64(view: DataView, offset: number): number {
    const typed: any = view;
    if (typed && typeof typed.getBigInt64 === "function") {
      return Number(typed.getBigInt64(offset, false));
    }
    const hi = view.getInt32(offset, false);
    const lo = view.getUint32(offset + 4, false);
    return hi * 4294967296 + lo;
  }

  export function readAsciiNumber(view: DataView, offset: number, width: number): number {
    let text = "";
    for (let i = 0; i < width; i += 1) {
      text += String.fromCharCode(view.getUint8(offset + i));
    }
    const n = Number(text.trim());
    if (Number.isFinite(n)) {
      return n;
    }
    return Number.NaN;
  }

  function columnReadExpression(column: FixiTableColumn): string {
    const base = `rowBase + ${column.offset}`;
    switch (column.code) {
      case "L":
        return `(view.getUint8(${base}) === 84 || view.getUint8(${base}) === 116 ? 1 : 0)`;
      case "X":
      case "B":
        return `view.getUint8(${base})`;
      case "I":
        return `view.getInt16(${base}, false)`;
      case "J":
        return `view.getInt32(${base}, false)`;
      case "K":
        return `FixiFitsTable.readInt64(view, ${base})`;
      case "E":
        return `view.getFloat32(${base}, false)`;
      case "D":
        return `view.getFloat64(${base}, false)`;
      case "A":
        return `FixiFitsTable.readAsciiNumber(view, ${base}, ${Math.max(1, column.repeat)})`;
      default:
        return "Number.NaN";
    }
  }

  function normalizeRangeFilter(filter: string): string {
    let text = String(filter || "");
    text = text.replace(
      /([a-zA-Z][a-zA-Z0-9_]*) *= *([\-]?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+\-]?[0-9]+)?) *: *([\-]?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+\-]?[0-9]+)?)/g,
      "($1 >= $2 && $1 <= $3)"
    );
    text = text.replace(
      /([a-zA-Z][a-zA-Z0-9_]*) *= *([\-]?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+\-]?[0-9]+)?) *:/g,
      "$1 >= $2"
    );
    text = text.replace(
      /([a-zA-Z][a-zA-Z0-9_]*) *= *:([\-]?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+\-]?[0-9]+)?)/g,
      "$1 <= $2"
    );
    return text;
  }

  function compileFilter(layout: FixiTableLayout, filter: string): (view: DataView, rowBase: number) => boolean {
    const aliases: Record<string, string> = {
      abs: "Math.abs",
      acos: "Math.acos",
      asin: "Math.asin",
      atan: "Math.atan",
      atan2: "Math.atan2",
      ceil: "Math.ceil",
      cos: "Math.cos",
      exp: "Math.exp",
      floor: "Math.floor",
      log: "Math.log",
      log10: "Math.log10",
      max: "Math.max",
      min: "Math.min",
      pow: "Math.pow",
      round: "Math.round",
      sin: "Math.sin",
      sqrt: "Math.sqrt",
      tan: "Math.tan",
      trunc: "Math.trunc"
    };
    const passthrough: Record<string, boolean> = {
      Infinity: true,
      Math: true,
      NaN: true,
      false: true,
      null: true,
      true: true,
      undefined: true
    };

    const normalized = normalizeRangeFilter(filter);
    let replaced = normalized;
    replaced = replaced.replace(/([^\w$]|^)([A-Za-z][A-Za-z0-9_]*)(?=[^\w$]|$)/g, (m, prefix, name) => {
      if (passthrough[name]) {
        return `${prefix}${name}`;
      }
      const column = layout.byName[name] || layout.byName[name.toUpperCase()] || layout.byName[name.toLowerCase()];
      if (column) {
        return `${prefix}(${columnReadExpression(column)})`;
      }
      if (aliases[name]) {
        return `${prefix}${aliases[name]}`;
      }
      throw new Error(`unknown FITS table column in filter: ${name}`);
    });

    let fn: any;
    try {
      // eslint-disable-next-line no-new-func
      fn = new Function("view", "rowBase", `"use strict"; return !!(${replaced});`);
    } catch (error) {
      throw new Error(`invalid FITS filter expression: ${filter}`);
    }

    return function evalFilter(view: DataView, rowBase: number): boolean {
      return !!fn(view, rowBase);
    };
  }

  function readNumericValue(view: DataView, rowBase: number, column: FixiTableColumn): number {
    const offset = rowBase + column.offset;
    switch (column.code) {
      case "L":
        return view.getUint8(offset) === 84 || view.getUint8(offset) === 116 ? 1 : 0;
      case "X":
      case "B":
        return view.getUint8(offset);
      case "I":
        return view.getInt16(offset, false);
      case "J":
        return view.getInt32(offset, false);
      case "K":
        return readInt64(view, offset);
      case "E":
        return view.getFloat32(offset, false);
      case "D":
        return view.getFloat64(offset, false);
      case "A":
        return readAsciiNumber(view, offset, Math.max(1, column.repeat));
      default:
        return Number.NaN;
    }
  }

  function findColumn(layout: FixiTableLayout, name: string): FixiTableColumn | null {
    if (!name) {
      return null;
    }
    return layout.byName[name] || layout.byName[name.toUpperCase()] || layout.byName[name.toLowerCase()] || null;
  }

  function pickXYColumns(layout: FixiTableLayout, columnsText: any): { x: FixiTableColumn; y: FixiTableColumn } {
    const names = String(columnsText || "")
      .trim()
      .split(/[,\s]+/)
      .filter((v) => !!v);
    const defaultsX = ["X", "x"];
    const defaultsY = ["Y", "y"];

    let x = names.length > 0 ? findColumn(layout, names[0]) : null;
    let y = names.length > 1 ? findColumn(layout, names[1]) : null;

    if (!x) {
      for (let i = 0; i < defaultsX.length; i += 1) {
        x = findColumn(layout, defaultsX[i]);
        if (x) {
          break;
        }
      }
    }
    if (!y) {
      for (let i = 0; i < defaultsY.length; i += 1) {
        y = findColumn(layout, defaultsY[i]);
        if (y) {
          break;
        }
      }
    }

    if (!x || !y) {
      const numeric = layout.columns.filter((col) => isNumericColumn(col));
      if (!x && numeric.length >= 1) {
        x = numeric[0];
      }
      if (!y && numeric.length >= 2) {
        y = numeric[1];
      }
    }

    if (!x || !y) {
      throw new Error("unable to resolve X/Y columns for FITS table binning");
    }

    return { x, y };
  }

  function parseBinValue(requestBin: any, defaultBin: number): number {
    let bin = toFiniteNumber(requestBin);
    if (bin === null || bin === 0) {
      bin = defaultBin;
    }
    if (!bin || !Number.isFinite(bin)) {
      bin = 1;
    }
    if (bin < 0) {
      bin = 1 / Math.abs(bin);
    }
    if (!bin || !Number.isFinite(bin) || bin <= 0) {
      bin = 1;
    }
    return bin;
  }

  function computeColumnRange(
    view: DataView,
    dataOffset: number,
    rowWidth: number,
    rowCount: number,
    column: FixiTableColumn
  ): { min: number; max: number } {
    let min = Number.POSITIVE_INFINITY;
    let max = Number.NEGATIVE_INFINITY;
    for (let row = 0; row < rowCount; row += 1) {
      const rowBase = dataOffset + row * rowWidth;
      const value = readNumericValue(view, rowBase, column);
      if (!Number.isFinite(value)) {
        continue;
      }
      if (value < min) {
        min = value;
      }
      if (value > max) {
        max = value;
      }
    }

    if (!Number.isFinite(min) || !Number.isFinite(max)) {
      min = 0;
      max = 0;
    }
    return { min, max };
  }

  function formatCardValue(value: any): string {
    if (value === true) {
      return "T";
    }
    if (value === false) {
      return "F";
    }
    if (typeof value === "string") {
      return `'${value.replace(/'/g, "''")}'`;
    }
    if (typeof value === "number") {
      if (!Number.isFinite(value)) {
        return "0";
      }
      if (Number.isInteger(value)) {
        return String(value);
      }
      return Number(value).toPrecision(15);
    }
    return String(value);
  }

  function makeCard(name: string, value: any, comment?: string): string {
    const key = (String(name || "").slice(0, 8) + "        ").slice(0, 8);
    const rhs = formatCardValue(value);
    const text = `${key}= ${rhs}${comment ? ` /${comment}` : ""}`;
    return (text + " ".repeat(FITS_CARD_SIZE)).slice(0, FITS_CARD_SIZE);
  }

  function cardKey(card: string): string {
    return String(card || "").slice(0, 8).trim();
  }

  function setCard(cards: string[], key: string, value: any, comment?: string): void {
    const wanted = String(key || "").trim();
    if (!wanted) {
      return;
    }
    const next = makeCard(wanted, value, comment);
    for (let i = 0; i < cards.length; i += 1) {
      if (cardKey(cards[i]) === wanted) {
        cards[i] = next;
        return;
      }
    }
    let endIndex = cards.length;
    for (let i = 0; i < cards.length; i += 1) {
      if (cardKey(cards[i]) === "END") {
        endIndex = i;
        break;
      }
    }
    cards.splice(endIndex, 0, next);
  }

  function copyWcs(
    head: Record<string, any>,
    xCol: FixiTableColumn,
    yCol: FixiTableColumn,
    xcen: number,
    ycen: number,
    nx: number,
    ny: number,
    bin: number
  ): void {
    const xIndex = xCol.index;
    const yIndex = yCol.index;
    const xPrefix = String(xIndex);
    const yPrefix = String(yIndex);

    const copyRaw = (from: string, to: string): void => {
      if (head[from] !== undefined) {
        head[to] = head[from];
      }
    };

    copyRaw(`TCTYP${xPrefix}`, "CTYPE1");
    copyRaw(`TCRVL${xPrefix}`, "CRVAL1");
    copyRaw(`TCROT${xPrefix}`, "CROTA1");
    copyRaw(`TCTYP${yPrefix}`, "CTYPE2");
    copyRaw(`TCRVL${yPrefix}`, "CRVAL2");
    copyRaw(`TCROT${yPrefix}`, "CROTA2");

    if (head[`TCDLT${xPrefix}`] !== undefined) {
      head.CDELT1 = Number(head[`TCDLT${xPrefix}`]) * bin;
    }
    if (head[`TCDLT${yPrefix}`] !== undefined) {
      head.CDELT2 = Number(head[`TCDLT${yPrefix}`]) * bin;
    }

    if (head[`TCRPX${xPrefix}`] !== undefined) {
      head.CRPIX1 = Number(head[`TCRPX${xPrefix}`]) - (xcen - nx / 2) - 0.5;
    }
    if (head[`TCRPX${yPrefix}`] !== undefined) {
      head.CRPIX2 = Number(head[`TCRPX${yPrefix}`]) - (ycen - ny / 2) - 0.5;
    }

    const ltm11 = toFiniteNumber(head.LTM1_1);
    const ltm12 = toFiniteNumber(head.LTM1_2);
    const ltm21 = toFiniteNumber(head.LTM2_1);
    const ltm22 = toFiniteNumber(head.LTM2_2);

    head.LTM1_1 = (ltm11 === null ? 1 : ltm11) / bin;
    head.LTM1_2 = (ltm12 === null ? 0 : ltm12) / bin;
    head.LTM2_1 = (ltm21 === null ? 0 : ltm21) / bin;
    head.LTM2_2 = (ltm22 === null ? 1 : ltm22) / bin;
    head.LTV1 = nx / 2 - xcen / bin;
    head.LTV2 = ny / 2 - ycen / bin;
  }

  export function extractTableImage(
    bytes: Uint8Array,
    hdu: FixiParsedHdu,
    request: FixiRequestOptions,
    defaults: any
  ): FixiTableBinningResult {
    const layout = resolveTableLayout(hdu);
    const tableDefaults = defaults && defaults.table ? defaults.table : {};
    const defaultBin = toFiniteNumber(tableDefaults.bin) || 1;
    const bin = parseBinValue(request.bin, defaultBin);

    const xdimBase = toFiniteNumber(request.xdim);
    const ydimBase = toFiniteNumber(request.ydim);
    const xdimDefault = toFiniteNumber(tableDefaults.xdim) || 4096;
    const ydimDefault = toFiniteNumber(tableDefaults.ydim) || 4096;
    const xdim = xdimBase && xdimBase > 0 ? xdimBase : xdimDefault;
    const ydim = ydimBase && ydimBase > 0 ? ydimBase : ydimDefault;

    const nx = Math.max(1, Math.floor(xdim / bin + 0.5));
    const ny = Math.max(1, Math.floor(ydim / bin + 0.5));

    const filterText = String(request.filter || "").trim();
    const columnsText = String(request.columns || "").trim();
    const picked = pickXYColumns(layout, columnsText);
    const xCol = picked.x;
    const yCol = picked.y;

    const dataStart = hdu.dataOffset;
    const rowWidth = layout.rowWidth;
    const rowCount = layout.rowCount;
    const dataEnd = dataStart + rowWidth * rowCount;
    if (dataEnd > bytes.length) {
      throw new Error(`truncated FITS table payload in HDU ${hdu.index}`);
    }

    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

    const xRange = {
      min: xCol.min,
      max: xCol.max
    };
    const yRange = {
      min: yCol.min,
      max: yCol.max
    };
    if (xRange.min === null || xRange.max === null) {
      const range = computeColumnRange(view, dataStart, rowWidth, rowCount, xCol);
      xRange.min = range.min;
      xRange.max = range.max;
    }
    if (yRange.min === null || yRange.max === null) {
      const range = computeColumnRange(view, dataStart, rowWidth, rowCount, yCol);
      yRange.min = range.min;
      yRange.max = range.max;
    }

    const cxReq = toFiniteNumber(request.xcen);
    const cyReq = toFiniteNumber(request.ycen);
    const xcen = cxReq && cxReq !== 0 ? cxReq : ((xRange.min || 0) + (xRange.max || 0)) / 2;
    const ycen = cyReq && cyReq !== 0 ? cyReq : ((yRange.min || 0) + (yRange.max || 0)) / 2;

    const xStart = xcen - xdim / 2;
    const yStart = ycen - ydim / 2;

    const image = new Int32Array(nx * ny);
    const rowFilter = filterText ? compileFilter(layout, filterText) : () => true;

    for (let row = 0; row < rowCount; row += 1) {
      const rowBase = dataStart + row * rowWidth;
      if (!rowFilter(view, rowBase)) {
        continue;
      }

      const xv = readNumericValue(view, rowBase, xCol);
      const yv = readNumericValue(view, rowBase, yCol);
      if (!Number.isFinite(xv) || !Number.isFinite(yv)) {
        continue;
      }

      const x = Math.floor((xv - xStart) / bin);
      const y = Math.floor((yv - yStart) / bin);
      if (x < 0 || x >= nx || y < 0 || y >= ny) {
        continue;
      }

      image[y * nx + x] += 1;
    }

    let dmin = Number.POSITIVE_INFINITY;
    let dmax = Number.NEGATIVE_INFINITY;
    for (let i = 0; i < image.length; i += 1) {
      const v = image[i];
      if (v < dmin) {
        dmin = v;
      }
      if (v > dmax) {
        dmax = v;
      }
    }
    if (!Number.isFinite(dmin)) {
      dmin = 0;
      dmax = 0;
    }

    const head = Object.assign({}, layout.head);
    head.SIMPLE = true;
    head.BITPIX = 32;
    head.NAXIS = 2;
    head.NAXIS1 = nx;
    head.NAXIS2 = ny;
    head.TABMIN1 = xRange.min;
    head.TABMIN2 = yRange.min;
    copyWcs(head, xCol, yCol, xcen, ycen, nx, ny, bin);

    const cards = layout.cards.slice();
    setCard(cards, "SIMPLE", true, "Standard FITS Image");
    setCard(cards, "BITPIX", 32, "FITS Data type");
    setCard(cards, "NAXIS", 2, "Number of Axes");
    setCard(cards, "NAXIS1", nx, "Axis Dimension");
    setCard(cards, "NAXIS2", ny, "Axis Dimension");
    setCard(cards, "TABMIN1", xRange.min, "");
    setCard(cards, "TABMIN2", yRange.min, "");
    setCard(cards, "LTV1", head.LTV1, "");
    setCard(cards, "LTV2", head.LTV2, "");
    setCard(cards, "LTM1_1", head.LTM1_1, "");
    setCard(cards, "LTM1_2", head.LTM1_2, "");
    setCard(cards, "LTM2_1", head.LTM2_1, "");
    setCard(cards, "LTM2_2", head.LTM2_2, "");
    if (head.CTYPE1 !== undefined) {
      setCard(cards, "CTYPE1", head.CTYPE1, "");
    }
    if (head.CTYPE2 !== undefined) {
      setCard(cards, "CTYPE2", head.CTYPE2, "");
    }
    if (head.CRVAL1 !== undefined) {
      setCard(cards, "CRVAL1", head.CRVAL1, "");
    }
    if (head.CRVAL2 !== undefined) {
      setCard(cards, "CRVAL2", head.CRVAL2, "");
    }
    if (head.CRPIX1 !== undefined) {
      setCard(cards, "CRPIX1", head.CRPIX1, "");
    }
    if (head.CRPIX2 !== undefined) {
      setCard(cards, "CRPIX2", head.CRPIX2, "");
    }
    if (head.CDELT1 !== undefined) {
      setCard(cards, "CDELT1", head.CDELT1, "");
    }
    if (head.CDELT2 !== undefined) {
      setCard(cards, "CDELT2", head.CDELT2, "");
    }

    const tableMeta: any = {};
    for (let i = 0; i < layout.columns.length; i += 1) {
      const col = layout.columns[i];
      tableMeta[col.name] = {
        type: col.type,
        size: col.size,
        width: col.width,
        rept: col.repeat,
        offs: col.offset,
        unit: col.unit,
        disp: col.disp,
        zero: col.zero,
        scale: col.scale,
        min: col.min,
        max: col.max,
        ith: col.index
      };
    }
    tableMeta.width = layout.rowWidth;
    tableMeta.length = layout.rowCount;
    tableMeta.bin = bin;
    tableMeta.binMode = String(request.binMode || defaults.binMode || "s");
    tableMeta.filter = filterText;
    tableMeta.columns = columnsText || `${xCol.name} ${yCol.name}`;
    tableMeta.xcol = xCol.name;
    tableMeta.ycol = yCol.name;
    tableMeta.nx = nx;
    tableMeta.ny = ny;
    tableMeta.cx = xcen;
    tableMeta.cy = ycen;
    tableMeta.xdim = xdim;
    tableMeta.ydim = ydim;
    tableMeta.xcen = xcen;
    tableMeta.ycen = ycen;

    return {
      image,
      dmin,
      dmax,
      axis: [0, nx, ny],
      bitpix: 32,
      naxis: 2,
      head,
      cards,
      table: tableMeta
    };
  }
}
