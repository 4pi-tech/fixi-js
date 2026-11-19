// Writing FITS (spec 8): turns `Fixi.writeFITS` HDU descriptions into the
// WASM writer's requests. Encoding, headers and checksums are in Rust.
namespace FixiFitsWriter {
  const DTYPES: Array<[any, string]> = [
    [Uint8Array, "uint8"],
    [Uint8ClampedArray, "uint8"],
    [Int8Array, "int8"],
    [Int16Array, "int16"],
    [Uint16Array, "uint16"],
    [Int32Array, "int32"],
    [Uint32Array, "uint32"],
    [Float32Array, "float32"],
    [Float64Array, "float64"]
  ];

  // Typed array -> [dtype, little-endian bytes]. Plain arrays become f64.
  function pixels(data: any): [string, Uint8Array] {
    let array = data;
    if (Array.isArray(array)) {
      array = Float64Array.from(array);
    }
    let dtype: string | null = null;
    if (typeof BigInt64Array !== "undefined" && array instanceof BigInt64Array) {
      dtype = "int64";
    } else if (typeof BigUint64Array !== "undefined" && array instanceof BigUint64Array) {
      dtype = "uint64";
    } else {
      for (const [ctor, name] of DTYPES) {
        if (array instanceof ctor) {
          dtype = name;
          break;
        }
      }
    }
    if (!dtype) {
      throw new Error("writeFITS: data must be a typed array or an array of numbers");
    }
    // Typed arrays are in the platform's byte order: little-endian on every
    // engine fixi runs on (WASM itself is little-endian).
    const bytes = new Uint8Array(array.buffer, array.byteOffset, array.byteLength);
    return [dtype, bytes];
  }

  // A JSON-safe card value; bigints become exact decimal text.
  function cardValue(value: any): { value: any; valueType?: string } {
    if (typeof value === "bigint") {
      return { value: value.toString(), valueType: "biginteger" };
    }
    if (typeof value === "number" && !Number.isFinite(value)) {
      return { value: null };
    }
    return { value: value === undefined ? null : value };
  }

  // A flat keyword object, in its own key order, as cards.
  function flatCards(values: Record<string, any>): any[] {
    const cards: any[] = [];
    for (const key of Object.keys(values)) {
      const m = /^(HISTORY|COMMENT)__\d+$/.exec(key);
      if (m) {
        cards.push({ keyword: m[1], kind: "commentary", comment: String(values[key]) });
      } else {
        cards.push(Object.assign({ keyword: key }, cardValue(values[key])));
      }
    }
    return cards;
  }

  function cardObjects(cards: any[]): any[] {
    return cards.map((c) => {
      if (typeof c === "string") {
        return c;
      }
      const out = Object.assign({}, c);
      if (typeof c.value === "bigint") {
        Object.assign(out, cardValue(c.value));
      }
      return out;
    });
  }

  /** One `Fixi.writeFITS` HDU as a WASM writer request. */
  export function request(hdu: FixiWriteHdu, index: number): FixiWasmRuntime.WriteHduRequest {
    if (!hdu || typeof hdu !== "object") {
      throw new Error(`writeFITS: HDU ${index} must be an object`);
    }
    const opts: any = {};
    const anyHdu = hdu as any;
    // A Fixi.readImage result: its file cards, then its current values.
    const isReadImage = Array.isArray(anyHdu.cards) && anyHdu.header && !Array.isArray(anyHdu.header);
    if (isReadImage) {
      opts.header = anyHdu.cards.slice();
      opts.values = anyHdu.header;
    } else if (Array.isArray(hdu.header)) {
      opts.header = cardObjects(hdu.header);
    } else if (hdu.header && typeof hdu.header === "object") {
      opts.header = flatCards(hdu.header);
    }
    // A read image's shape has at least two axes; its header knows better.
    if (hdu.shape && !isReadImage) {
      opts.shape = hdu.shape.map(Number);
    }
    if (hdu.bitpix !== undefined && hdu.bitpix !== null) {
      opts.bitpix = Number(hdu.bitpix);
    }
    if (hdu.scaling) {
      opts.scaling = { bzero: hdu.scaling.bzero, bscale: hdu.scaling.bscale };
      if (hdu.blank === undefined && hdu.scaling.blank !== undefined && hdu.scaling.blank !== null) {
        opts.blank = String(hdu.scaling.blank);
      }
    }
    if (hdu.blank !== undefined && hdu.blank !== null) {
      opts.blank = String(hdu.blank);
    }
    if (hdu.checksum !== undefined) {
      opts.checksum = !!hdu.checksum;
    }
    if (hdu.data === undefined || hdu.data === null) {
      if (index !== 0) {
        throw new Error(`writeFITS: HDU ${index} has no data (only the primary HDU may be empty)`);
      }
      return { opts };
    }
    const [dtype, data] = pixels(hdu.data);
    opts.dtype = dtype;
    return { opts, data };
  }
}
