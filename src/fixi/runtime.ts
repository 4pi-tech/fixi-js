namespace FixiRuntime {
  export function install(Fixi: any): void {
    Fixi.configureForJS9 = function configureForJS9(adapter: any, cfg: any): any {
      let normalized;
      let compliance;

      if (!adapter || typeof adapter !== 'object') {
        throw new Error('Fixi.configureForJS9() requires an adapter object');
      }

      cfg = cfg || {};
      normalized = Fixi.buildJS9Options(cfg.globalOpts || {}, cfg.userFits || null);

      adapter.options = adapter.options || {};
      adapter.options.extlist = normalized.extlist;
      adapter.options.table = normalized.table;
      adapter.options.image = normalized.image;
      adapter.options.binMode = cfg.globalOpts && cfg.globalOpts.binMode ? cfg.globalOpts.binMode : 's';
      // Raw colour frames (spec 10): "bilinear" (default), "superpixel" or
      // "none", and an optional pattern override; each load can override both.
      adapter.options.debayer = cfg.globalOpts && cfg.globalOpts.debayer ? cfg.globalOpts.debayer : 'bilinear';
      // RGB XISF images: one colour image (default) or one HDU per channel.
      adapter.options.combineRgb = !(cfg.globalOpts && cfg.globalOpts.combineRgb === false);
      if (cfg.globalOpts && cfg.globalOpts.cfaPattern) {
        adapter.options.cfaPattern = cfg.globalOpts.cfaPattern;
      }

      compliance = cfg.fitsCompliance;
      if (!compliance && cfg.globalOpts) {
        compliance = cfg.globalOpts.fitsCompliance;
      }

      adapter.options.fitsCompliance = FixiCore.normalizeComplianceMode(
        Fixi,
        compliance || Fixi.COMPLIANCE_MODES.STRICT
      );

      FixiCore.setIfDefined(adapter.options, 'handler', cfg.handler);
      FixiCore.setIfDefined(adapter.options, 'error', cfg.error);
      FixiCore.setIfDefined(adapter.options, 'waiting', cfg.waiting);

      if (typeof adapter.maxFITSMemory === 'function' && FixiCore.isNumber(cfg.maxMemory) && cfg.maxMemory > 0) {
        adapter.maxFITSMemory(cfg.maxMemory);
      }

      return adapter.options;
    };

    Fixi.init = function init(options?: FixiInitOptions): Promise<any> {
      return FixiWasmRuntime.init(options).then(() => Fixi);
    };

    // Internal: the WASM runtime (documents, handles, counters). Not part of
    // the public API; used by the test suite.
    Fixi._wasm = FixiWasmRuntime;

    Fixi.ready = function ready(): boolean {
      return FixiWasmRuntime.isReady();
    };

    Fixi.inspectFITS = function inspectFITS(source: any, options?: FixiInitOptions): Promise<FixiFitsSummary> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() => FixiRustAdapter.inspectSource(source, strict));
    };

    Fixi.extractHDU = function extractHDU(source: any, hduIndex: number, options?: FixiInitOptions): Promise<any> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() => FixiRustAdapter.extractFromSource(source, hduIndex, strict));
    };

    /**
     * Reads an image as a typed array: `options.output` "f32" (default,
     * Float32Array, what extractHDU gives JS9), "f64" (Float64Array) or
     * "native" (the stored type: Uint16Array, Int32Array, BigInt64Array,
     * ...). `hduIndex` null / undefined: the first image HDU.
     * `options.region` / `options.stride` / `options.thumbnail` read part of
     * the image (the header's NAXISn and WCS then describe that part).
     */
    Fixi.readImage = function readImage(
      source: any,
      hduIndex?: number | null,
      options?: FixiReadImageOptions
    ): Promise<FixiTypedImage> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() =>
        FixiRustAdapterHdu.readTypedImage(source, hduIndex, strict, options || {})
      );
    };

    /**
     * Header cards of an HDU in file order: `{keyword, kind, value,
     * valueType, comment}`. `CONTINUE` strings are joined, `HIERARCH`
     * keywords named without the prefix (`"ESO DET CHIP NAME"`). For a
     * tile-compressed image, the header of the image it holds.
     */
    Fixi.getHeader = function getHeader(
      source: any,
      hduIndex: number,
      options?: FixiInitOptions
    ): Promise<FixiHeaderCard[]> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() => FixiRustAdapterHdu.getHeader(source, hduIndex || 0, strict));
    };

    /**
     * Opens a FITS file without loading it whole (spec 7, part 2): headers
     * are read block by block, then each read fetches only what it needs
     * (the rows of a region, one compressed HDU, one table). `source` is a
     * Blob / File, a byte array, or `{ size, read(start, end) }` resolving to
     * those bytes (e.g. a Node file handle). XISF files are read whole, and
     * gzip / bzip2 / compress (.Z) files are not supported (inflate them first).
     * The JS9 path (`extractHDU`, the adapter) is unchanged.
     */
    Fixi.open = function open(source: any, options?: FixiInitOptions): Promise<FixiLazy.Document> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() => FixiLazy.Document.open(FixiLazy.reader(source), strict));
    };

    /**
     * Writes a FITS file (spec 8): the first HDU is the primary one (an
     * image, or empty when it has no `data`), the others image extensions.
     * Returns the file's bytes; warnings go to `options.warnings` if it is
     * an array.
     */
    /**
     * The edited file as a Blob: the new header and slices of `original`
     * (the File / Blob the document was opened from), nothing copied.
     */
    Fixi.editedBlob = function editedBlob(original: Blob, edit: FixiHeaderEdit, type?: string): Blob {
      const parts: BlobPart[] = edit.parts.map((p: any) => (p instanceof Uint8Array ? (p as BlobPart) : original.slice(p.start, p.end)));
      return new Blob(parts, { type: type || original.type || 'application/fits' });
    };

    Fixi.writeFITS = function writeFITS(hdus: FixiWriteHdu[], options?: FixiWriteOptions): Promise<Uint8Array> {
      return FixiWasmRuntime.init(options).then(() => {
        if (!Array.isArray(hdus) || hdus.length === 0) {
          throw new Error("writeFITS: expected a non-empty array of HDUs");
        }
        const requests = hdus.map((hdu, i) => FixiFitsWriter.request(hdu, i));
        const out = FixiWasmRuntime.writeFits(requests);
        if (options && Array.isArray(options.warnings)) {
          options.warnings.push(...out.warnings);
        }
        return out.bytes;
      });
    };

    /** Columns of a table HDU (BINTABLE or ASCII TABLE): `{nrows, columns}`. */
    Fixi.readTable = function readTable(source: any, hduIndex: number, options?: FixiInitOptions): Promise<FixiTableInfo> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() => FixiRustAdapterHdu.readTable(source, hduIndex, strict));
    };

    /**
     * One column of a table HDU, by name (case-insensitive) or field number
     * (from 1), rows `start..end`: a typed array for numbers (BigInt64Array
     * for 64-bit integers, interleaved pairs for complex), an array for
     * strings, booleans and variable-length columns.
     */
    Fixi.readColumn = function readColumn(
      source: any,
      hduIndex: number,
      column: string | number,
      options?: FixiReadColumnOptions
    ): Promise<FixiColumn> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() =>
        FixiRustAdapterHdu.readColumn(source, hduIndex, column, strict, options || {})
      );
    };

    /**
     * The rows of a table HDU that pass `filter` (the binning filter's
     * language), sorted on `sort` (a column; `descending` for largest
     * first): row numbers from 0, in display order (spec 14).
     */
    Fixi.selectRows = function selectRows(
      source: any,
      hduIndex: number,
      options?: FixiSelectRowsOptions
    ): Promise<Uint32Array> {
      const strict =
        FixiCore.normalizeComplianceMode(Fixi, options && options.fitsCompliance) === Fixi.COMPLIANCE_MODES.STRICT;
      return FixiWasmRuntime.init(options).then(() =>
        FixiRustAdapterHdu.selectRows(source, hduIndex, strict, options)
      );
    };

    Fixi.createRustWasmAdapter = function createRustWasmAdapter(): any {
      if (!FixiWasmRuntime.isReady()) {
        throw new Error('Fixi Rust/WASM runtime is not initialized; call Fixi.init() first');
      }

      return FixiRustAdapter.createAdapter();
    };

    Fixi.computeStarMetrics = function computeStarMetrics(
      image: any,
      width: number,
      height: number,
      options?: FixiInitOptions & { sigmaThreshold?: number; minSize?: number; maxSize?: number; maxRadius?: number; maxStarsReturned?: number }
    ): Promise<any> {
      return FixiWasmRuntime.init(options).then(() =>
        FixiWasmRuntime.computeStarMetrics(image, width, height, options || {})
      );
    };

    Fixi.createXisfAdapter = function createXisfAdapter(): any {
      // The Rust/WASM core dispatches FITS and XISF internally based on the
      // input magic bytes, so the same adapter object handles both formats.
      return Fixi.createRustWasmAdapter();
    };
  }
}
