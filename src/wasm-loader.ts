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
      instantiated = hasDOM() ? await loadWasmInBrowser(wasmURL) : await loadWasmInNode(wasmURL);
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
  export class WasmImage {
    private handle: number;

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

    /** Pixels copied into a JS-owned array (WASM memory may grow and detach views). */
    copyData(): Float32Array {
      const exports = currentExports();
      const ptr = exports.fixi_img_data_ptr(this.live());
      const len = exports.fixi_img_data_len(this.handle);
      if (!ptr || len <= 0) {
        return new Float32Array(0);
      }
      return new Float32Array(new Float32Array(exports.memory.buffer, ptr, len));
    }

    /** zscale on the pixels in place, without a round trip through JS. */
    zscale(width: number, height: number, options: any): any {
      const exports = currentExports();
      const ptr = exports.fixi_img_data_ptr(this.live());
      const len = exports.fixi_img_data_len(this.handle);
      return runZscale(ptr, len, width, height, options);
    }

    /** Star metrics on the pixels in place, without a round trip through JS. */
    starMetrics(width: number, height: number, options: any): any {
      const exports = currentExports();
      const ptr = exports.fixi_img_data_ptr(this.live());
      const len = exports.fixi_img_data_len(this.handle);
      return runStarMetrics(ptr, len, width, height, options);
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

  /** A FITS / XISF file copied once into WASM memory and parsed once. */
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

    readImageHandle(index: number): WasmImage {
      const img = check(
        currentExports().fixi_doc_read_image(this.live(), index, 0, 0, errOut()),
        "unknown FITS extraction error"
      );
      return new WasmImage(img);
    }

    readImage(index: number): { metaJson: string; image: Float32Array } {
      const img = this.readImageHandle(index);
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

  // Runs `fn` on a WASM copy of `data` as f32 (non-finite values become NaN).
  function withFloatInput<T>(data: ArrayLike<number>, fn: (ptr: number, len: number) => T): T {
    const exports = currentExports();
    const len = Math.max(0, Math.trunc((data as any).length || 0));
    if (len === 0) {
      return fn(0, 0);
    }
    const ptr = exports.fixi_alloc(len * 4);
    if (!ptr) {
      throw new Error("unable to allocate WASM input buffer");
    }
    try {
      const view = new Float32Array(exports.memory.buffer, ptr, len);
      if (data instanceof Float32Array) {
        view.set(data);
      } else {
        for (let i = 0; i < len; i += 1) {
          const value = Number((data as any)[i]);
          view[i] = Number.isFinite(value) ? value : Number.NaN;
        }
      }
      return fn(ptr, len);
    } finally {
      exports.fixi_dealloc(ptr, len * 4);
    }
  }

  function runZscale(ptr: number, len: number, width: number, height: number, options: any): any {
    const exports = currentExports();
    const contrast = Number(options && options.contrast);
    const numsamples = Number(options && options.numsamples);
    const perline = Number(options && options.perline);
    const buf = check(
      exports.fixi_zscale(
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

  function runStarMetrics(ptr: number, len: number, width: number, height: number, options: any): any {
    const exports = currentExports();
    const opts = options || {};
    const pick = (value: any, fallback: number) => (Number.isFinite(Number(value)) ? Number(value) : fallback);
    const buf = check(
      exports.fixi_star_metrics(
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
    return withFloatInput(data, (ptr, len) => runZscale(ptr, len, width, height, options));
  }

  export function computeStarMetrics(data: ArrayLike<number>, width: number, height: number, options: any): any {
    if (!data || typeof (data as any).length !== "number") {
      throw new Error("computeStarMetrics() requires array-like image data");
    }
    return withFloatInput(data, (ptr, len) => runStarMetrics(ptr, len, width, height, options));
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
