namespace FixiWasmRuntime {
  // Handle-based ABI of rust/fixi-wasm. Functions return i32: > 0 a handle,
  // 0 success, < 0 an error code; `errOut` receives the handle of a JSON
  // error buffer {code, message}.
  interface WasmExports {
    memory: WebAssembly.Memory;
    fixi_version_ptr(): number;
    fixi_version_len(): number;
    fixi_alloc(len: number): number;
    fixi_dealloc(ptr: number, len: number): void;
    fixi_doc_open(ptr: number, len: number, flags: number, errOut: number): number;
    fixi_doc_close(doc: number): number;
    fixi_doc_summary(doc: number): number;
    fixi_doc_read_image(doc: number, index: number, optsPtr: number, optsLen: number, errOut: number): number;
    fixi_img_meta(img: number): number;
    fixi_img_data_ptr(img: number): number;
    fixi_img_data_len(img: number): number;
    fixi_img_data_bytes(img: number): number;
    fixi_img_dtype(img: number): number;
    fixi_img_free(img: number): number;
    fixi_zscale(
      ptr: number,
      len: number,
      width: number,
      height: number,
      contrast: number,
      numsamples: number,
      perline: number,
      errOut: number
    ): number;
    fixi_zscale_f64(
      ptr: number,
      len: number,
      width: number,
      height: number,
      contrast: number,
      numsamples: number,
      perline: number,
      errOut: number
    ): number;
    fixi_star_metrics_f64(
      ptr: number,
      len: number,
      width: number,
      height: number,
      sigmaThreshold: number,
      minSize: number,
      maxSize: number,
      maxRadius: number,
      maxStarsReturned: number,
      errOut: number
    ): number;
    fixi_star_metrics(
      ptr: number,
      len: number,
      width: number,
      height: number,
      sigmaThreshold: number,
      minSize: number,
      maxSize: number,
      maxRadius: number,
      maxStarsReturned: number,
      errOut: number
    ): number;
    fixi_doc_read_table(doc: number, index: number, errOut: number): number;
    fixi_doc_header(doc: number, index: number, errOut: number): number;
    fixi_doc_editable_cards(doc: number, index: number, errOut: number): number;
    fixi_doc_edit_header(doc: number, index: number, ptr: number, len: number, errOut: number): number;
    fixi_doc_read_column(doc: number, index: number, optsPtr: number, optsLen: number, errOut: number): number;
    fixi_doc_bin_table(doc: number, index: number, optsPtr: number, optsLen: number, errOut: number): number;
    fixi_doc_select_rows(doc: number, index: number, optsPtr: number, optsLen: number, errOut: number): number;
    fixi_blob_meta(blob: number): number;
    fixi_blob_data_ptr(blob: number): number;
    fixi_blob_data_bytes(blob: number): number;
    fixi_blob_free(blob: number): number;
    fixi_source_new(len: number): number;
    fixi_source_supply(source: number, offset: number, ptr: number, len: number): number;
    fixi_source_missing(source: number): number;
    fixi_source_clear(source: number): number;
    fixi_source_free(source: number): number;
    fixi_doc_open_source(source: number, flags: number, errOut: number): number;
    fixi_writer_new(): number;
    fixi_writer_add(
      writer: number,
      optsPtr: number,
      optsLen: number,
      dataPtr: number,
      dataLen: number,
      errOut: number
    ): number;
    fixi_writer_finish(writer: number, errOut: number): number;
    fixi_writer_free(writer: number): number;
    fixi_buf_ptr(buf: number): number;
    fixi_buf_len(buf: number): number;
    fixi_buf_free(buf: number): number;
  }

  let wasmExports: WasmExports | null = null;
  let wasmInitPromise: Promise<WasmExports> | null = null;
  let resolvedBaseURL = "";

  const decoder = new TextDecoder("utf-8");

  function hasDOM(): boolean {
    return typeof document !== "undefined";
  }

  // The core is read from disk only in Node itself: a Web Worker has no
  // document either, yet loads it with fetch. A page with a DOM keeps fetch
  // even when it exposes process (an Electron renderer).
  function useNodeLoader(): boolean {
    return !hasDOM() && typeof process !== "undefined" && !!process.versions && !!process.versions.node;
  }

  function hasProtocol(value: string): boolean {
    return /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(value);
  }

  function normalizeBaseURL(baseURL: string): string {
    if (!baseURL) {
      return "";
    }
    return baseURL.endsWith("/") ? baseURL : `${baseURL}/`;
  }

  function dirnameFromPath(pathValue: string): string {
    if (!pathValue) {
      return "";
    }

    const queryIndex = pathValue.indexOf("?");
    const hashIndex = pathValue.indexOf("#");
    let end = pathValue.length;

    if (queryIndex >= 0) {
      end = Math.min(end, queryIndex);
    }
    if (hashIndex >= 0) {
      end = Math.min(end, hashIndex);
    }

    const clean = pathValue.slice(0, end);
    const slash = clean.lastIndexOf("/");
    if (slash < 0) {
      return "";
    }

    return clean.slice(0, slash + 1);
  }

  function resolveBaseURL(options?: FixiInitOptions): string {
    if (options && options.baseURL) {
      return normalizeBaseURL(options.baseURL);
    }

    const globalBase = (globalThis as any).__FIXI_BASE_URL;
    if (typeof globalBase === "string" && globalBase.length > 0) {
      return normalizeBaseURL(globalBase);
    }

    if (hasDOM()) {
      const script = document.currentScript as HTMLScriptElement | null;
      if (script && typeof script.src === "string" && script.src.length > 0) {
        return normalizeBaseURL(dirnameFromPath(script.src));
      }
    }

    return "";
  }

  function joinPath(base: string, entry: string): string {
    if (!base) {
      return entry;
    }

    if (hasProtocol(entry) || entry.startsWith("/") || entry.startsWith("./") || entry.startsWith("../")) {
      return entry;
    }

    return `${normalizeBaseURL(base)}${entry}`;
  }

  function toNodePath(value: string): string {
    const req = typeof require === "function" ? require : (globalThis as any).require;
    if (!req) {
      throw new Error("Node require() is not available");
    }

    const pathMod = req("node:path");
    if (value.startsWith("file://")) {
      const urlMod = req("node:url");
      return urlMod.fileURLToPath(value);
    }

    if (hasProtocol(value)) {
      throw new Error(`Node runtime cannot load remote URL: ${value}`);
    }

    if (pathMod.isAbsolute(value)) {
      return value;
    }

    return pathMod.resolve(process.cwd(), value);
  }

  async function loadWasmInBrowser(wasmURL: string): Promise<WebAssembly.WebAssemblyInstantiatedSource> {
    const imports: WebAssembly.Imports = {};

    if (typeof WebAssembly.instantiateStreaming === "function") {
      try {
        const response = await fetch(wasmURL);
        if (!response.ok) {
          throw new Error(`unable to load WASM: ${wasmURL}`);
        }
        return await WebAssembly.instantiateStreaming(response, imports);
      } catch (error) {
        // fallback to arrayBuffer path below
      }
    }

    const response = await fetch(wasmURL);
    if (!response.ok) {
      throw new Error(`unable to load WASM: ${wasmURL}`);
    }

    const bytes = await response.arrayBuffer();
    return WebAssembly.instantiate(bytes, imports);
  }

  async function loadWasmInNode(wasmURL: string): Promise<WebAssembly.WebAssemblyInstantiatedSource> {
    const req = typeof require === "function" ? require : (globalThis as any).require;
    if (!req) {
      throw new Error("Node require() is not available");
    }

    const fs = req("node:fs");
    const wasmPath = toNodePath(wasmURL);
    const bytes = fs.readFileSync(wasmPath);

    return WebAssembly.instantiate(bytes, {});
  }

  async function initializeWasm(options?: FixiInitOptions): Promise<WasmExports> {
    const baseURL = resolveBaseURL(options);
    const wasmURL = options && options.wasmURL ? options.wasmURL : joinPath(baseURL, "fixi_core.wasm");

    let instantiated: WebAssembly.WebAssemblyInstantiatedSource;
    try {
      instantiated = useNodeLoader() ? await loadWasmInNode(wasmURL) : await loadWasmInBrowser(wasmURL);
    } catch (error) {
      // The default build uses WebAssembly SIMD (Chrome 91+, Firefox 89+,
      // Safari 16.4+, Node 16.4+). Older runtimes reject the module.
      if (error instanceof WebAssembly.CompileError) {
        throw new Error(
          `${wasmURL} could not be compiled (${error.message}). If the file is intact, this runtime ` +
            "may lack WebAssembly SIMD, which fixi_core.wasm uses (Chrome 91+, Firefox 89+, " +
            "Safari 16.4+, Node 16.4+); `npm run build:wasm:scalar` builds a version without it."
        );
      }
      throw error;
    }
    const exports = instantiated.instance.exports as unknown as WasmExports;

    if (!exports || typeof exports.fixi_doc_open !== "function") {
      throw new Error("fixi_core.wasm does not expose the expected ABI");
    }

    wasmExports = exports;
    errOutPtr = 0;
    resolvedBaseURL = baseURL;
    return exports;
  }

  function currentExports(): WasmExports {
    if (!wasmExports) {
      throw new Error("Fixi WASM runtime is not initialized. Call Fixi.init() first.");
    }
    return wasmExports;
  }

  function readUtf8FromMemory(ptr: number, len: number): string {
    const exports = currentExports();
    if (!ptr || len <= 0) {
      return "";
    }

    const view = new Uint8Array(exports.memory.buffer, ptr, len);
    return decoder.decode(view);
  }

  // Scratch u32 for `errOut`, allocated once per instance.
  let errOutPtr = 0;

  function errOut(): number {
    const exports = currentExports();
    if (!errOutPtr) {
      errOutPtr = exports.fixi_alloc(4);
    }
    new DataView(exports.memory.buffer).setUint32(errOutPtr, 0, true);
    return errOutPtr;
  }

  // Reads a buffer handle as UTF-8 and frees it.
  function takeBuffer(buf: number): string {
    const exports = currentExports();
    try {
      return readUtf8FromMemory(exports.fixi_buf_ptr(buf), exports.fixi_buf_len(buf));
    } finally {
      exports.fixi_buf_free(buf);
    }
  }

  function takeJson(buf: number, what: string): any {
    if (buf <= 0) {
      throw new Error(`${what}: invalid handle (code ${buf})`);
    }
    const text = takeBuffer(buf);
    try {
      return JSON.parse(text);
    } catch (_error) {
      throw new Error(`unable to parse ${what} JSON returned by WASM runtime`);
    }
  }

  // Turns a negative return code into an Error carrying the Rust message.
  function check(rc: number, fallback: string): number {
    if (rc > 0 || rc === 0) {
      return rc;
    }
    const exports = currentExports();
    let errBuf = 0;
    if (errOutPtr) {
      const view = new DataView(exports.memory.buffer);
      errBuf = view.getUint32(errOutPtr, true);
      view.setUint32(errOutPtr, 0, true);
    }
    let message = fallback;
    let code = "unknown";
    if (errBuf) {
      try {
        const parsed = JSON.parse(takeBuffer(errBuf));
        message = String(parsed.message || fallback);
        code = String(parsed.code || code);
      } catch (_error) {
        // keep the fallback message
      }
    }
    const error: any = new Error(message);
    error.code = code;
    error.rc = rc;
    throw error;
  }

  // Copies `bytes` into a fresh WASM block; ownership of the block is the
  // caller's (hand it to fixi_doc_open, or fixi_dealloc it).
  function copyIn(bytes: Uint8Array): number {
    const exports = currentExports();
    const ptr = exports.fixi_alloc(bytes.length);
    if (!ptr) {
      throw new Error("unable to allocate WASM input buffer");
    }
    new Uint8Array(exports.memory.buffer, ptr, bytes.length).set(bytes);
    counters.bytesCopiedIn += bytes.length;
    return ptr;
  }

  const counters = { documentsOpened: 0, documentsClosed: 0, bytesCopiedIn: 0 };

  const registry: any =
    typeof (globalThis as any).FinalizationRegistry === "function"
      ? new (globalThis as any).FinalizationRegistry((held: { kind: string; handle: number }) => {
          // Safety net only: normal paths close explicitly.
          if (!wasmExports) {
            return;
          }
          if (held.kind === "doc") {
            wasmExports.fixi_doc_close(held.handle);
          } else {
            wasmExports.fixi_img_free(held.handle);
          }
        })
      : null;

  export function init(options?: FixiInitOptions): Promise<WasmExports> {
    if (wasmExports) {
      return Promise.resolve(wasmExports);
    }

    if (!wasmInitPromise) {
      wasmInitPromise = initializeWasm(options).catch((error) => {
        wasmInitPromise = null;
        throw error;
      });
    }

    return wasmInitPromise;
  }

  export function isReady(): boolean {
    return !!wasmExports;
  }

  export function getBaseURL(): string {
    return resolvedBaseURL;
  }

  export function version(): string {
    const exports = currentExports();
    return readUtf8FromMemory(exports.fixi_version_ptr(), exports.fixi_version_len());
  }

  /** A decoded image kept in WASM memory; free it when done. */
  /** `fixi_img_dtype` codes, from 1. */
  const DTYPES = ["uint8", "int8", "int16", "uint16", "int32", "uint32", "int64", "uint64", "float32", "float64"];

  /** Typed-array constructor for each pixel dtype the core returns. */
  const TYPED_ARRAYS: Record<string, any> = {
    uint8: Uint8Array,
    int8: Int8Array,
    int16: Int16Array,
    uint16: Uint16Array,
    int32: Int32Array,
    uint32: Uint32Array,
    int64: BigInt64Array,
    uint64: BigUint64Array,
    float32: Float32Array,
    float64: Float64Array
  };

  export class WasmImage {
    private handle: number;
    private dtypeCache: string | null = null;

    constructor(handle: number) {
      this.handle = handle;
      if (registry) {
        registry.register(this, { kind: "img", handle }, this);
      }
    }

    private live(): number {
      if (!this.handle) {
        throw new Error("WasmImage used after free()");
      }
      return this.handle;
    }

    metaJson(): string {
      const buf = currentExports().fixi_img_meta(this.live());
      check(buf, "invalid image handle");
      return takeBuffer(buf);
    }

    /** Element type of the pixels: `float32`, `float64`, `uint16`, ... */
    dtype(): string {
      if (!this.dtypeCache) {
        const code = check(currentExports().fixi_img_dtype(this.live()), "invalid image handle");
        this.dtypeCache = DTYPES[code - 1];
        if (!this.dtypeCache) {
          throw new Error(`unknown pixel type code ${code}`);
        }
      }
      return this.dtypeCache;
    }

    /**
     * Pixels copied into a JS-owned typed array of the image's dtype (WASM
     * memory may grow and detach views): Float32Array for the default
     * output, Float64Array, Uint16Array, BigInt64Array, ...
     */
    copyData(): FixiTypedArray {
      const exports = currentExports();
      const ptr = exports.fixi_img_data_ptr(this.live());
      const bytes = exports.fixi_img_data_bytes(this.handle);
      const Ctor = TYPED_ARRAYS[this.dtype()];
      if (!Ctor) {
        throw new Error(`unknown pixel dtype ${this.dtype()}`);
      }
      if (!ptr || bytes <= 0) {
        return new Ctor(0);
      }
      // A copy through a typed view of WASM memory (ptr is aligned for the
      // type); 2-3x faster than ArrayBuffer.slice in V8.
      const length = bytes / Ctor.BYTES_PER_ELEMENT;
      return new Ctor(new Ctor(exports.memory.buffer, ptr, length));
    }

    // f32 and f64 pixels are analysed in place; anything else must be read
    // with output f32 / f64 first.
    private floatInput(): { ptr: number; len: number; wide: boolean } {
      const exports = currentExports();
      const dtype = this.dtype();
      if (dtype !== "float32" && dtype !== "float64") {
        throw new Error(`analysis needs float32 or float64 pixels, this image is ${dtype}`);
      }
      return {
        ptr: exports.fixi_img_data_ptr(this.live()),
        len: exports.fixi_img_data_len(this.handle),
        wide: dtype === "float64"
      };
    }

    /** zscale on the pixels in place, without a round trip through JS. */
    zscale(width: number, height: number, options: any): any {
      const input = this.floatInput();
      return runZscale(input.ptr, input.len, width, height, options, input.wide);
    }

    /** Star metrics on the pixels in place, without a round trip through JS. */
    starMetrics(width: number, height: number, options: any): any {
      const input = this.floatInput();
      return runStarMetrics(input.ptr, input.len, width, height, options, input.wide);
    }

    free(): void {
      if (!this.handle) {
        return;
      }
      if (registry) {
        registry.unregister(this);
      }
      currentExports().fixi_img_free(this.handle);
      this.handle = 0;
    }
  }

  // Calls `fn` with `value` as JSON in WASM memory.
  function withJson(value: any, fn: (ptr: number, len: number) => number): number {
    const exports = currentExports();
    const json = new TextEncoder().encode(JSON.stringify(value === undefined ? {} : value));
    const ptr = exports.fixi_alloc(json.length);
    try {
      new Uint8Array(exports.memory.buffer, ptr, json.length).set(json);
      return check(fn(ptr, json.length), "unknown table error");
    } finally {
      exports.fixi_dealloc(ptr, json.length);
    }
  }

  // Reads a blob (metadata JSON + payload, copied out) and frees it.
  function takeBlob(blob: number): { meta: any; bytes: Uint8Array } {
    const exports = currentExports();
    try {
      const meta = takeJson(check(exports.fixi_blob_meta(blob), "invalid blob"), "table");
      const ptr = exports.fixi_blob_data_ptr(blob);
      const len = exports.fixi_blob_data_bytes(blob);
      // The payload is unaligned in WASM memory: copy the bytes, then view.
      const bytes = ptr && len > 0 ? new Uint8Array(exports.memory.buffer.slice(ptr, ptr + len)) : new Uint8Array(0);
      return { meta, bytes };
    } finally {
      exports.fixi_blob_free(blob);
    }
  }

  // JSON options for fixi_doc_read_image, or "" for a plain read.
  function imageRequest(options?: FixiReadImageOptions): string {
    if (!options) {
      return "";
    }
    const out: any = {};
    if (options.output) {
      out.output = String(options.output);
    }
    if (options.region) {
      // `end` entries that are null / undefined / Infinity mean "to the end".
      const ends = (options.region.end || []).map((e: any) =>
        e === null || e === undefined || e === Infinity ? null : e
      );
      out.region = { start: options.region.start || [], end: ends };
    }
    if (options.stride) {
      out.stride = options.stride;
    }
    if (options.thumbnail) {
      out.thumbnail = options.thumbnail;
    }
    if (options.debayer && options.debayer !== "none") {
      out.debayer = String(options.debayer);
    }
    if (options.cfaPattern) {
      out.cfaPattern = String(options.cfaPattern);
    }
    if (options.combineRgb) {
      out.combineRgb = true;
    }
    return Object.keys(out).length ? JSON.stringify(out) : "";
  }

  /** A FITS / XISF file copied once into WASM memory and parsed once. */
  /**
   * Bytes of a lazily read file, supplied range by range (spec 7, part 2).
   * See `FixiLazy` for the fetch-and-retry loop.
   */
  export class WasmSource {
    private handle: number;

    constructor(length: number) {
      this.handle = check(currentExports().fixi_source_new(length), "invalid source length");
    }

    get id(): number {
      if (!this.handle) {
        throw new Error("source is closed");
      }
      return this.handle;
    }

    /** Copies `bytes` in as the file's bytes at `offset`. */
    supply(offset: number, bytes: Uint8Array): void {
      const exports = currentExports();
      if (!bytes.length) return;
      const ptr = exports.fixi_alloc(bytes.length);
      try {
        new Uint8Array(exports.memory.buffer, ptr, bytes.length).set(bytes);
        check(exports.fixi_source_supply(this.id, offset, ptr, bytes.length), "cannot supply bytes");
      } finally {
        exports.fixi_dealloc(ptr, bytes.length);
      }
    }

    /** Ranges `[start, end)` the last calls needed and did not have. */
    missing(): Array<[number, number]> {
      return JSON.parse(takeBuffer(check(currentExports().fixi_source_missing(this.id), "invalid source")));
    }

    /** Drops the supplied bytes; returns how many were held. */
    clear(): number {
      return currentExports().fixi_source_clear(this.id);
    }

    free(): void {
      if (this.handle) {
        currentExports().fixi_source_free(this.handle);
        this.handle = 0;
      }
    }
  }

  export class WasmDocument {
    private handle: number;

    private constructor(handle: number) {
      this.handle = handle;
      if (registry) {
        registry.register(this, { kind: "doc", handle }, this);
      }
    }

    static open(bytes: Uint8Array, strict: boolean): WasmDocument {
      const exports = currentExports();
      if (!bytes || bytes.length === 0) {
        throw new Error("input buffer is empty");
      }
      const ptr = copyIn(bytes);
      // fixi_doc_open owns the block from here on, success or not.
      const handle = check(
        exports.fixi_doc_open(ptr, bytes.length, strict ? 1 : 0, errOut()),
        "unknown FITS parse error"
      );
      counters.documentsOpened += 1;
      return new WasmDocument(handle);
    }

    /** A document reading through `source` (fails with code "source" until its header bytes are supplied). */
    static openSource(source: WasmSource, strict: boolean): WasmDocument {
      const handle = check(
        currentExports().fixi_doc_open_source(source.id, strict ? 1 : 0, errOut()),
        "unknown FITS parse error"
      );
      counters.documentsOpened += 1;
      return new WasmDocument(handle);
    }

    get isOpen(): boolean {
      return this.handle > 0;
    }

    private live(): number {
      if (!this.handle) {
        throw new Error("WasmDocument used after close()");
      }
      return this.handle;
    }

    summaryJson(): string {
      const buf = currentExports().fixi_doc_summary(this.live());
      check(buf, "invalid document handle");
      return takeBuffer(buf);
    }

    /** `options.output`: "f32" (default), "f64" or "native". */
    readImageHandle(index: number, options?: FixiReadImageOptions): WasmImage {
      const exports = currentExports();
      const request = imageRequest(options);
      const err = errOut();
      let img: number;
      if (request) {
        const json = new TextEncoder().encode(request);
        const ptr = exports.fixi_alloc(json.length);
        try {
          new Uint8Array(exports.memory.buffer, ptr, json.length).set(json);
          img = exports.fixi_doc_read_image(this.live(), index, ptr, json.length, err);
        } finally {
          exports.fixi_dealloc(ptr, json.length);
        }
      } else {
        img = exports.fixi_doc_read_image(this.live(), index, 0, 0, err);
      }
      return new WasmImage(check(img, "unknown FITS extraction error"));
    }

    /** Header cards of HDU `index`, in file order (JSON). */
    headerJson(index: number): string {
      const buf = check(currentExports().fixi_doc_header(this.live(), index, errOut()), "unknown header error");
      return takeBuffer(buf);
    }

    /** Layout of the table in HDU `index` (JSON). */
    readTableJson(index: number): string {
      const buf = check(currentExports().fixi_doc_read_table(this.live(), index, errOut()), "unknown table error");
      return takeBuffer(buf);
    }

    /** A column: `{meta, bytes}` (bytes empty for JSON-valued columns). */
    readColumn(index: number, options: any): { meta: any; bytes: Uint8Array } {
      const exports = currentExports();
      const live = this.live();
      return takeBlob(withJson(options, (ptr, len) => exports.fixi_doc_read_column(live, index, ptr, len, errOut())));
    }

    /** Bins the events of table HDU `index` for JS9 (request + defaults). */
    /** The cards of HDU `index` a user may edit (spec 11), JSON. */
    editableCardsJson(index: number): string {
      const buf = check(currentExports().fixi_doc_editable_cards(this.live(), index, errOut()), "unknown header error");
      return takeBuffer(buf);
    }

    /** HDU `index` with its header rebuilt: the parts (meta) and the new header (bytes). */
    editHeader(index: number, request: any): { meta: any; bytes: Uint8Array } {
      const exports = currentExports();
      const live = this.live();
      return takeBlob(withJson(request, (ptr, len) => exports.fixi_doc_edit_header(live, index, ptr, len, errOut())));
    }

    binTable(index: number, request: any): { meta: any; image: Int32Array } {
      const exports = currentExports();
      const live = this.live();
      const blob = takeBlob(withJson(request, (ptr, len) => exports.fixi_doc_bin_table(live, index, ptr, len, errOut())));
      const image = new Int32Array(blob.bytes.buffer, blob.bytes.byteOffset, blob.bytes.byteLength / 4);
      return { meta: blob.meta, image };
    }

    /** Rows of table HDU `index` passing a filter, sorted (spec 14). */
    selectRows(index: number, request: FixiSelectRowsOptions): Uint32Array {
      const exports = currentExports();
      const live = this.live();
      const blob = takeBlob(withJson(request || {}, (ptr, len) => exports.fixi_doc_select_rows(live, index, ptr, len, errOut())));
      // Little-endian u32, copied out of WASM memory (and aligned).
      const rows = new Uint32Array(blob.meta.count);
      const view = new DataView(blob.bytes.buffer, blob.bytes.byteOffset, blob.bytes.byteLength);
      for (let i = 0; i < rows.length; i += 1) {
        rows[i] = view.getUint32(i * 4, true);
      }
      return rows;
    }

    readImage(index: number, options?: FixiReadImageOptions): { metaJson: string; image: any } {
      const img = this.readImageHandle(index, options);
      try {
        return { metaJson: img.metaJson(), image: img.copyData() };
      } finally {
        img.free();
      }
    }

    close(): void {
      if (!this.handle) {
        return;
      }
      if (registry) {
        registry.unregister(this);
      }
      currentExports().fixi_doc_close(this.handle);
      this.handle = 0;
      counters.documentsClosed += 1;
    }
  }

  /** One HDU for `writeFits`: JSON options and the pixels' bytes. */
  export interface WriteHduRequest {
    opts: any;
    /** Little-endian bytes of `opts.dtype`; absent for an empty primary. */
    data?: Uint8Array;
  }

  /** Writes a FITS file (spec 8): the bytes and the writer's warnings. */
  export function writeFits(hdus: WriteHduRequest[]): { bytes: Uint8Array; warnings: FixiWarning[] } {
    const exports = currentExports();
    const writer = check(exports.fixi_writer_new(), "cannot create a FITS writer");
    try {
      for (const hdu of hdus) {
        const json = new TextEncoder().encode(JSON.stringify(hdu.opts || {}));
        const data = hdu.data || new Uint8Array(0);
        const optsPtr = exports.fixi_alloc(json.length);
        const dataPtr = data.length ? exports.fixi_alloc(data.length) : 0;
        try {
          new Uint8Array(exports.memory.buffer, optsPtr, json.length).set(json);
          if (dataPtr) {
            new Uint8Array(exports.memory.buffer, dataPtr, data.length).set(data);
          }
          check(
            exports.fixi_writer_add(writer, optsPtr, json.length, dataPtr, data.length, errOut()),
            "unknown FITS writing error"
          );
        } finally {
          exports.fixi_dealloc(optsPtr, json.length);
          if (dataPtr) {
            exports.fixi_dealloc(dataPtr, data.length);
          }
        }
      }
      const blob = takeBlob(check(exports.fixi_writer_finish(writer, errOut()), "unknown FITS writing error"));
      return { bytes: blob.bytes, warnings: blob.meta.warnings || [] };
    } finally {
      exports.fixi_writer_free(writer);
    }
  }

  export function openDocument(bytes: Uint8Array, strict: boolean): WasmDocument {
    return WasmDocument.open(bytes, strict);
  }

  /** One-shot summary; prefer a cached WasmDocument for repeated access. */
  export function parseSummary(bytes: Uint8Array, strict: boolean): string {
    const doc = WasmDocument.open(bytes, strict);
    try {
      return doc.summaryJson();
    } finally {
      doc.close();
    }
  }

  /** One-shot image read; prefer a cached WasmDocument for repeated access. */
  export function extractImage(
    bytes: Uint8Array,
    hduIndex: number,
    strict: boolean
  ): { metaJson: string; image: Float32Array } {
    const doc = WasmDocument.open(bytes, strict);
    try {
      return doc.readImage(hduIndex);
    } finally {
      doc.close();
    }
  }

  // Runs `fn` on a WASM copy of `data`: as f64 for a Float64Array (no
  // precision lost), as f32 otherwise (non-finite values become NaN).
  function withFloatInput<T>(data: ArrayLike<number>, fn: (ptr: number, len: number, wide: boolean) => T): T {
    const exports = currentExports();
    const len = Math.max(0, Math.trunc((data as any).length || 0));
    const wide = data instanceof Float64Array;
    if (len === 0) {
      return fn(0, 0, wide);
    }
    const size = wide ? 8 : 4;
    const ptr = exports.fixi_alloc(len * size);
    if (!ptr) {
      throw new Error("unable to allocate WASM input buffer");
    }
    try {
      if (wide) {
        new Float64Array(exports.memory.buffer, ptr, len).set(data as Float64Array);
      } else {
        const view = new Float32Array(exports.memory.buffer, ptr, len);
        if (data instanceof Float32Array) {
          view.set(data);
        } else {
          for (let i = 0; i < len; i += 1) {
            const value = Number((data as any)[i]);
            view[i] = Number.isFinite(value) ? value : Number.NaN;
          }
        }
      }
      return fn(ptr, len, wide);
    } finally {
      exports.fixi_dealloc(ptr, len * size);
    }
  }

  function runZscale(ptr: number, len: number, width: number, height: number, options: any, wide = false): any {
    const exports = currentExports();
    const contrast = Number(options && options.contrast);
    const numsamples = Number(options && options.numsamples);
    const perline = Number(options && options.perline);
    const buf = check(
      (wide ? exports.fixi_zscale_f64 : exports.fixi_zscale)(
        ptr,
        len,
        Math.max(0, Math.trunc(Number(width) || 0)),
        Math.max(0, Math.trunc(Number(height) || 0)),
        Number.isFinite(contrast) ? contrast : 0.25,
        Number.isFinite(numsamples) ? Math.max(0, Math.trunc(numsamples)) : 600,
        Number.isFinite(perline) ? Math.max(0, Math.trunc(perline)) : 120,
        errOut()
      ),
      "unknown zscale error"
    );
    const parsed = takeJson(buf, "zscale");
    const z1 = Number(parsed && parsed.z1);
    const z2 = Number(parsed && parsed.z2);
    if (!Number.isFinite(z1) || !Number.isFinite(z2)) {
      throw new Error("invalid zscale values returned by WASM runtime");
    }
    return {
      z1,
      z2,
      samples: Number(parsed && parsed.samples) || 0,
      algorithm: parsed && parsed.algorithm ? String(parsed.algorithm) : "fixi-zscale-wasm-v1"
    };
  }

  function runStarMetrics(ptr: number, len: number, width: number, height: number, options: any, wide = false): any {
    const exports = currentExports();
    const opts = options || {};
    const pick = (value: any, fallback: number) => (Number.isFinite(Number(value)) ? Number(value) : fallback);
    const buf = check(
      (wide ? exports.fixi_star_metrics_f64 : exports.fixi_star_metrics)(
        ptr,
        len,
        Math.max(0, Math.trunc(Number(width) || 0)),
        Math.max(0, Math.trunc(Number(height) || 0)),
        pick(opts.sigmaThreshold, 5.0),
        Math.max(0, Math.trunc(pick(opts.minSize, 3))),
        Math.max(0, Math.trunc(pick(opts.maxSize, 1024))),
        pick(opts.maxRadius, 12.0),
        Math.max(0, Math.trunc(pick(opts.maxStarsReturned, 500))),
        errOut()
      ),
      "unknown star metrics error"
    );
    return takeJson(buf, "star metrics");
  }

  export function computeZscale(
    data: ArrayLike<number>,
    width: number,
    height: number,
    options: any
  ): { z1: number; z2: number; samples: number; algorithm: string } {
    if (!data || typeof (data as any).length !== "number") {
      throw new Error("computeZscale() requires array-like image data");
    }
    return withFloatInput(data, (ptr, len, wide) => runZscale(ptr, len, width, height, options, wide));
  }

  export function computeStarMetrics(data: ArrayLike<number>, width: number, height: number, options: any): any {
    if (!data || typeof (data as any).length !== "number") {
      throw new Error("computeStarMetrics() requires array-like image data");
    }
    return withFloatInput(data, (ptr, len, wide) => runStarMetrics(ptr, len, width, height, options, wide));
  }

  /** Counters for tests: documents opened / closed, bytes copied into WASM. */
  export function stats(): { documentsOpened: number; documentsClosed: number; bytesCopiedIn: number } {
    return Object.assign({}, counters);
  }

  /** Current size of WASM linear memory, in bytes. */
  export function memoryBytes(): number {
    return currentExports().memory.buffer.byteLength;
  }
}
