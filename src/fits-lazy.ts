// Lazy documents (spec 7, part 2): a file read range by range from a Blob
// (or any random-access reader) instead of being copied whole into WASM
// memory.
//
// Design: asynchronous pre-fetch. The main thread has no synchronous Blob
// reads (FileReaderSync is Worker-only), so Rust never calls back into
// JavaScript. It works synchronously on the ranges it was given; a call that
// needs more fails with the error code "source" after recording every range
// the call needs. We fetch those ranges (merged when close together),
// supply them and make the call again: one round to open per HDU header,
// and one or two per read. Supplied bytes are dropped after each call.
namespace FixiLazy {
  /** Ranges closer than this are fetched as one. */
  const MERGE_GAP = 64 * 1024;

  /** A random-access reader: `read(start, end)` resolves to those bytes. */
  export interface Reader {
    size: number;
    read(start: number, end: number): Promise<Uint8Array>;
  }

  /** A Blob / File, a byte array, or a reader. */
  export function reader(source: any): Reader {
    if (source && typeof source.read === "function" && Number.isFinite(source.size)) {
      return source as Reader;
    }
    if (typeof Blob !== "undefined" && source instanceof Blob) {
      return {
        size: source.size,
        read: async (start, end) => new Uint8Array(await source.slice(start, end).arrayBuffer())
      };
    }
    if (source instanceof ArrayBuffer) {
      source = new Uint8Array(source);
    }
    if (ArrayBuffer.isView(source)) {
      const bytes = new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
      return { size: bytes.length, read: async (start, end) => bytes.subarray(start, end) };
    }
    throw new Error("Fixi.open: expected a Blob / File, a byte array, or { size, read(start, end) }");
  }

  function merge(ranges: Array<[number, number]>): Array<[number, number]> {
    const sorted = ranges.slice().sort((a, b) => a[0] - b[0]);
    const out: Array<[number, number]> = [];
    for (const [s, e] of sorted) {
      const last = out[out.length - 1];
      if (last && s - last[1] <= MERGE_GAP) {
        last[1] = Math.max(last[1], e);
      } else {
        out.push([s, e]);
      }
    }
    return out;
  }

  /** Runs `call`, fetching what it asks for until it succeeds. */
  async function withBytes<T>(source: FixiWasmRuntime.WasmSource, input: Reader, call: () => T): Promise<T> {
    try {
      for (let round = 0; ; round += 1) {
        try {
          return call();
        } catch (error) {
          const missing = error && (error as any).code === "source" ? source.missing() : [];
          if (!missing.length || round > 10000) {
            throw error;
          }
          const ranges = merge(missing);
          const parts = await Promise.all(ranges.map(([s, e]) => input.read(s, e)));
          ranges.forEach(([s], i) => source.supply(s, parts[i]));
        }
      }
    } finally {
      source.clear();
    }
  }

  /** A FITS document read lazily. Close it when done. */
  export class Document {
    /** HDU summaries, as `Fixi.inspectFITS` gives them. */
    readonly hdus: FixiHduSummary[];
    /** Parse warnings. */
    readonly warnings: FixiWarning[];
    private summary: FixiFitsSummary;

    private constructor(
      private source: FixiWasmRuntime.WasmSource,
      private document: FixiWasmRuntime.WasmDocument,
      private input: Reader
    ) {
      const summary = JSON.parse(document.summaryJson());
      this.summary = summary;
      this.hdus = summary.hdus || [];
      this.warnings = summary.warnings || [];
    }

    static async open(input: Reader, strict: boolean): Promise<Document> {
      const magic = await input.read(0, Math.min(3, input.size));
      if ((magic[0] === 0x1f && (magic[1] === 0x8b || magic[1] === 0x9d)) || (magic[0] === 0x42 && magic[1] === 0x5a && magic[2] === 0x68)) {
        throw new Error("Fixi.open: gzip / bzip2 / compress (.Z) files cannot be read lazily; use Fixi.readImage, which inflates them");
      }
      const source = new FixiWasmRuntime.WasmSource(input.size);
      try {
        const document = await withBytes(source, input, () => FixiWasmRuntime.WasmDocument.openSource(source, strict));
        return new Document(source, document, input);
      } catch (error) {
        source.free();
        throw error;
      }
    }

    private run<T>(call: (doc: FixiWasmRuntime.WasmDocument) => T): Promise<T> {
      return withBytes(this.source, this.input, () => call(this.document));
    }

    /** As `Fixi.readImage`, reading only the bytes needed (rows of a region, or one compressed HDU). */
    readImage(hduIndex?: number | null, options?: FixiReadImageOptions): Promise<FixiTypedImage> {
      return this.run((doc) => FixiRustAdapterHdu.typedImageFrom(doc, this.summary, hduIndex, options || {}));
    }

    /** As `Fixi.getHeader` (no data read). */
    getHeader(hduIndex: number): Promise<FixiHeaderCard[]> {
      return this.run((doc) => JSON.parse(doc.headerJson(Number(hduIndex || 0))).cards);
    }

    /** As `Fixi.readTable` (the table's data unit is read once, then kept). */
    readTable(hduIndex: number): Promise<FixiTableInfo> {
      return this.run((doc) => JSON.parse(doc.readTableJson(Number(hduIndex))));
    }

    /** As `Fixi.selectRows`. */
    selectRows(hduIndex: number, options?: FixiSelectRowsOptions): Promise<Uint32Array> {
      return this.run((doc) => doc.selectRows(Number(hduIndex), FixiRustAdapterHdu.selectRequest(options)));
    }

    /** As `Fixi.readColumn`. */
    readColumn(hduIndex: number, column: string | number, options?: FixiReadColumnOptions): Promise<FixiColumn> {
      return this.run((doc) => FixiRustAdapterHdu.columnFrom(doc, hduIndex, column, options || {}));
    }

    /** The cards of an HDU a user may edit (spec 11; uncompressed FITS). */
    editableCards(hduIndex: number): Promise<FixiEditableCard[]> {
      return this.run((doc) => JSON.parse(doc.editableCardsJson(Number(hduIndex || 0))).cards);
    }

    /**
     * The file with HDU `hduIndex`'s header rebuilt from `cards` (the full,
     * ordered list of editable cards wanted). Nothing of the data is read or
     * copied (unless a checksum must be computed without a DATASUM).
     */
    editHeader(hduIndex: number, cards: FixiCardEdit[], options?: FixiHeaderEditOptions): Promise<FixiHeaderEdit> {
      return this.run((doc) => {
        const { meta, bytes } = doc.editHeader(Number(hduIndex || 0), { cards, checksum: options?.checksum });
        const header = bytes.slice();
        return {
          parts: (meta.parts as any[]).map((p) => (p.header ? header : { start: Number(p.start), end: Number(p.end) })),
          length: Number(meta.length),
          cards: meta.cards,
          warnings: meta.warnings || []
        };
      });
    }

    /** Frees the document's WASM memory. */
    close(): void {
      this.document.close();
      this.source.free();
    }
  }
}
