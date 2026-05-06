namespace FixiWasmRuntime {
  interface WasmExports {
    memory: WebAssembly.Memory;
    fixi_version_ptr(): number;
    fixi_version_len(): number;
    fixi_alloc(len: number): number;
    fixi_dealloc(ptr: number, len: number): void;
    fixi_parse_summary(ptr: number, len: number, strict: number): number;
    fixi_extract_image(ptr: number, len: number, hduIndex: number, strict: number): number;
    fixi_compute_zscale(
      ptr: number,
      len: number,
      width: number,
      height: number,
      contrast: number,
      numsamples: number,
      perline: number
    ): number;
    fixi_compute_star_metrics(
      ptr: number,
      len: number,
      width: number,
      height: number,
      sigmaThreshold: number,
      minSize: number,
      maxSize: number,
      maxRadius: number,
      maxStarsReturned: number
    ): number;
    fixi_last_json_ptr(): number;
    fixi_last_json_len(): number;
    fixi_last_image_ptr(): number;
    fixi_last_image_len(): number;
    fixi_last_error_ptr(): number;
    fixi_last_error_len(): number;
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

    const instantiated = hasDOM() ? await loadWasmInBrowser(wasmURL) : await loadWasmInNode(wasmURL);
    const exports = instantiated.instance.exports as unknown as WasmExports;

    if (!exports || typeof exports.fixi_parse_summary !== "function") {
      throw new Error("fixi_core.wasm does not expose the expected ABI");
    }

    wasmExports = exports;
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

  function readLastError(): string {
    const exports = currentExports();
    return readUtf8FromMemory(exports.fixi_last_error_ptr(), exports.fixi_last_error_len());
  }

  function withInputBuffer<T>(bytes: Uint8Array, fn: (ptr: number, len: number) => T): T {
    const exports = currentExports();
    const ptr = exports.fixi_alloc(bytes.length);
    if (!ptr) {
      throw new Error("unable to allocate WASM input buffer");
    }

    try {
      const mem = new Uint8Array(exports.memory.buffer, ptr, bytes.length);
      mem.set(bytes);
      return fn(ptr, bytes.length);
    } finally {
      exports.fixi_dealloc(ptr, bytes.length);
    }
  }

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

  export function parseSummary(bytes: Uint8Array, strict: boolean): string {
    const exports = currentExports();

    const rc = withInputBuffer(bytes, (ptr, len) => exports.fixi_parse_summary(ptr, len, strict ? 1 : 0));
    if (rc !== 0) {
      throw new Error(readLastError() || "unknown FITS summary parse error");
    }

    return readUtf8FromMemory(exports.fixi_last_json_ptr(), exports.fixi_last_json_len());
  }

  export function extractImage(
    bytes: Uint8Array,
    hduIndex: number,
    strict: boolean
  ): { metaJson: string; image: Float32Array } {
    const exports = currentExports();

    const rc = withInputBuffer(bytes, (ptr, len) =>
      exports.fixi_extract_image(ptr, len, hduIndex, strict ? 1 : 0)
    );

    if (rc !== 0) {
      throw new Error(readLastError() || "unknown FITS extraction error");
    }

    const metaJson = readUtf8FromMemory(exports.fixi_last_json_ptr(), exports.fixi_last_json_len());

    const imagePtr = exports.fixi_last_image_ptr();
    const imageLen = exports.fixi_last_image_len();
    let image = new Float32Array(0);

    if (imagePtr && imageLen > 0) {
      const view = new Float32Array(exports.memory.buffer, imagePtr, imageLen);
      image = new Float32Array(view);
    }

    return { metaJson, image };
  }

  export function computeZscale(
    data: ArrayLike<number>,
    width: number,
    height: number,
    options: any
  ): { z1: number; z2: number; samples: number; algorithm: string } {
    const exports = currentExports();
    if (!data || typeof (data as any).length !== "number") {
      throw new Error("computeZscale() requires array-like image data");
    }

    const len = Math.max(0, Math.trunc((data as any).length || 0));
    const floatData = new Float32Array(len);
    for (let i = 0; i < len; i += 1) {
      const value = Number((data as any)[i]);
      floatData[i] = Number.isFinite(value) ? value : Number.NaN;
    }

    const bytes = new Uint8Array(floatData.buffer);
    const contrast = Number(options && options.contrast);
    const numsamples = Number(options && options.numsamples);
    const perline = Number(options && options.perline);
    const safeContrast = Number.isFinite(contrast) ? contrast : 0.25;
    const safeSamples = Number.isFinite(numsamples) ? Math.trunc(numsamples) : 600;
    const safePerline = Number.isFinite(perline) ? Math.trunc(perline) : 120;
    const safeWidth = Number.isFinite(Number(width)) ? Math.trunc(Number(width)) : 0;
    const safeHeight = Number.isFinite(Number(height)) ? Math.trunc(Number(height)) : 0;

    const rc = withInputBuffer(bytes, (ptr, inputLen) =>
      exports.fixi_compute_zscale(
        ptr,
        inputLen,
        safeWidth,
        safeHeight,
        safeContrast,
        safeSamples,
        safePerline
      )
    );

    if (rc !== 0) {
      throw new Error(readLastError() || "unknown zscale error");
    }

    const json = readUtf8FromMemory(exports.fixi_last_json_ptr(), exports.fixi_last_json_len());
    let parsed: any;
    try {
      parsed = JSON.parse(json);
    } catch (error) {
      throw new Error("unable to parse zscale response from WASM runtime");
    }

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

  export function computeStarMetrics(
    data: ArrayLike<number>,
    width: number,
    height: number,
    options: any
  ): any {
    const exports = currentExports();
    if (!data || typeof (data as any).length !== "number") {
      throw new Error("computeStarMetrics() requires array-like image data");
    }

    const len = Math.max(0, Math.trunc((data as any).length || 0));
    const floatData = new Float32Array(len);
    for (let i = 0; i < len; i += 1) {
      const value = Number((data as any)[i]);
      floatData[i] = Number.isFinite(value) ? value : Number.NaN;
    }

    const bytes = new Uint8Array(floatData.buffer);
    const opts = options || {};
    const sigmaThreshold = Number.isFinite(Number(opts.sigmaThreshold))
      ? Number(opts.sigmaThreshold)
      : 5.0;
    const minSize = Number.isFinite(Number(opts.minSize)) ? Math.trunc(Number(opts.minSize)) : 3;
    const maxSize = Number.isFinite(Number(opts.maxSize)) ? Math.trunc(Number(opts.maxSize)) : 1024;
    const maxRadius = Number.isFinite(Number(opts.maxRadius)) ? Number(opts.maxRadius) : 12.0;
    const maxStarsReturned = Number.isFinite(Number(opts.maxStarsReturned))
      ? Math.trunc(Number(opts.maxStarsReturned))
      : 500;
    const safeWidth = Math.max(0, Math.trunc(Number(width)));
    const safeHeight = Math.max(0, Math.trunc(Number(height)));

    const rc = withInputBuffer(bytes, (ptr, inputLen) =>
      exports.fixi_compute_star_metrics(
        ptr,
        inputLen,
        safeWidth,
        safeHeight,
        sigmaThreshold,
        minSize,
        maxSize,
        maxRadius,
        maxStarsReturned
      )
    );

    if (rc !== 0) {
      throw new Error(readLastError() || "unknown star metrics error");
    }

    const json = readUtf8FromMemory(exports.fixi_last_json_ptr(), exports.fixi_last_json_len());
    try {
      return JSON.parse(json);
    } catch (error) {
      throw new Error("unable to parse star metrics response from WASM runtime");
    }
  }
}
