namespace FixiRustAdapterSource {
  function isGzipBytes(bytes: Uint8Array): boolean {
    return bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b;
  }

  function isBzip2Bytes(bytes: Uint8Array): boolean {
    return bytes.length >= 2 && bytes[0] === 0x42 && bytes[1] === 0x5a;
  }

  function isLzipBytes(bytes: Uint8Array): boolean {
    return bytes.length >= 4 && bytes[0] === 0xfd && bytes[1] === 0x37 && bytes[2] === 0x7a && bytes[3] === 0x58;
  }

  async function decompressGzip(bytes: Uint8Array): Promise<Uint8Array> {
    const req = FixiRustAdapterShared.nodeRequire();
    if (req) {
      const zlib = req("node:zlib");
      const out = zlib.gunzipSync(bytes);
      return new Uint8Array(out.buffer, out.byteOffset, out.byteLength);
    }

    if (typeof DecompressionStream !== "undefined") {
      const copy = new Uint8Array(bytes.length);
      copy.set(bytes);
      const stream = new Blob([copy.buffer]).stream().pipeThrough(new DecompressionStream("gzip"));
      const arrayBuffer = await new Response(stream).arrayBuffer();
      return new Uint8Array(arrayBuffer);
    }

    throw new Error("gzip input detected, but no gzip decoder is available in this runtime");
  }

  function normalizeDecodedBytes(decoded: any, compressionName: string): Uint8Array {
    if (decoded instanceof Uint8Array) {
      return decoded;
    }

    if (decoded instanceof ArrayBuffer) {
      return new Uint8Array(decoded);
    }

    if (FixiRustAdapterShared.isTypedArrayView(decoded)) {
      return new Uint8Array(decoded.buffer, decoded.byteOffset, decoded.byteLength);
    }

    throw new Error(`${compressionName} decoder returned unsupported output type`);
  }

  async function decodeWithRegisteredDecoder(compressionName: string, bytes: Uint8Array): Promise<Uint8Array | null> {
    const fixi = FixiRustAdapterShared.rootFixi();
    let decoder = null;
    let decoded: any;
    let copy: Uint8Array;

    if (fixi && typeof fixi.getCompressionDecoder === "function") {
      decoder = fixi.getCompressionDecoder(compressionName);
    } else if (fixi && fixi.compressionDecoders && typeof fixi.compressionDecoders === "object") {
      decoder = fixi.compressionDecoders[compressionName];
    }

    if (typeof decoder !== "function") {
      return null;
    }

    copy = new Uint8Array(bytes.length);
    copy.set(bytes);
    decoded = decoder(copy);
    if (decoded && typeof decoded.then === "function") {
      decoded = await decoded;
    }
    return normalizeDecodedBytes(decoded, compressionName);
  }

  async function decompressBzip2(bytes: Uint8Array): Promise<Uint8Array> {
    const hooked = await decodeWithRegisteredDecoder("bzip2", bytes);
    if (hooked) {
      return hooked;
    }

    if (typeof DecompressionStream !== "undefined") {
      try {
        const copy = new Uint8Array(bytes.length);
        copy.set(bytes);
        const stream = new Blob([copy.buffer]).stream().pipeThrough(new DecompressionStream("bzip2" as any));
        const arrayBuffer = await new Response(stream).arrayBuffer();
        return new Uint8Array(arrayBuffer);
      } catch (_error) {
        // Fall back to runtime-specific decoders.
      }
    }

    const req = FixiRustAdapterShared.nodeRequire();
    if (req) {
      const childProcess = req("node:child_process");
      const candidates = [
        { cmd: "bzip2", args: ["-d", "-c"] },
        { cmd: "bunzip2", args: ["-c"] }
      ];

      let lastFailure: any = null;
      for (let i = 0; i < candidates.length; i += 1) {
        const candidate = candidates[i];
        const result = childProcess.spawnSync(candidate.cmd, candidate.args, {
          input: bytes,
          encoding: "buffer",
          maxBuffer: Math.max(64 * 1024 * 1024, bytes.length * 16)
        });

        if (!result.error && result.status === 0 && result.stdout) {
          const out: Uint8Array = result.stdout;
          return new Uint8Array(out.buffer, out.byteOffset, out.byteLength);
        }

        lastFailure = result.error || result.stderr || result.status;
      }

      throw new Error(`unable to decompress bzip2 FITS payload: ${lastFailure || "bunzip2 command failed"}`);
    }

    throw new Error(
      "bzip2 input detected, but no bzip2 decoder is available in this runtime; register one with Fixi.registerCompressionDecoder('bzip2', decoder)"
    );
  }

  async function maybeDecompress(bytes: Uint8Array): Promise<{ bytes: Uint8Array; compression: string }> {
    if (isGzipBytes(bytes)) {
      return { bytes: await decompressGzip(bytes), compression: "gzip" };
    }

    if (isBzip2Bytes(bytes)) {
      return { bytes: await decompressBzip2(bytes), compression: "bzip2" };
    }

    if (FixiCompressZ.isCompressZ(bytes)) {
      return { bytes: FixiCompressZ.decompress(bytes), compression: "compress" };
    }

    if (isLzipBytes(bytes)) {
      throw new Error("lzip-compressed FITS payload is not supported yet");
    }

    return { bytes, compression: "none" };
  }

  async function readSourceBytes(source: any): Promise<Uint8Array> {
    if (source instanceof Uint8Array) {
      return source;
    }

    if (source instanceof ArrayBuffer) {
      return new Uint8Array(source);
    }

    if (FixiRustAdapterShared.isTypedArrayView(source)) {
      return new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
    }

    if (FixiRustAdapterShared.isBlobLike(source)) {
      const bytes = await source.arrayBuffer();
      return new Uint8Array(bytes);
    }

    if (typeof source === "string") {
      const response = await fetch(source);
      if (!response.ok) {
        throw new Error(`unable to fetch FITS source: ${source}`);
      }
      return new Uint8Array(await response.arrayBuffer());
    }

    throw new Error("unsupported FITS input; expected Blob, ArrayBuffer, TypedArray, Uint8Array, or URL");
  }

  function normalizeSummary(summaryRaw: string): FixiFitsSummary {
    let parsed: any;
    try {
      parsed = JSON.parse(summaryRaw);
    } catch (_error) {
      throw new Error("unable to parse FITS summary JSON returned by Rust backend");
    }

    const hdus = Array.isArray(parsed && parsed.hdus) ? parsed.hdus : [];

    return {
      api_version: String((parsed && parsed.api_version) || "unknown"),
      hdus: hdus.map((hdu: any) => ({
        index: Number(hdu.index || 0),
        kind: String(hdu.kind || "other"),
        bitpix: hdu.bitpix === null || hdu.bitpix === undefined ? null : Number(hdu.bitpix),
        naxis: hdu.naxis === null || hdu.naxis === undefined ? null : Number(hdu.naxis),
        axes: Array.isArray(hdu.axes) ? hdu.axes.map((axis: any) => Number(axis)) : [],
        extname: hdu.extname === null || hdu.extname === undefined ? null : String(hdu.extname),
        dataOffset: Number(hdu.dataOffset || 0),
        dataLength: Number(hdu.dataLength || 0),
        cardCount: Number(hdu.cardCount || 0),
        ...(hdu.compression
          ? {
              compression: {
                type: String(hdu.compression.type),
                tile: Array.isArray(hdu.compression.tile) ? hdu.compression.tile.map((t: any) => Number(t)) : [],
                quantize: hdu.compression.quantize === null || hdu.compression.quantize === undefined
                  ? null
                  : String(hdu.compression.quantize)
              }
            }
          : {})
      }))
    };
  }

  function isXisfBytes(bytes: Uint8Array): boolean {
    if (bytes.length < 8) {
      return false;
    }
    return (
      bytes[0] === 0x58 &&
      bytes[1] === 0x49 &&
      bytes[2] === 0x53 &&
      bytes[3] === 0x46 &&
      bytes[4] === 0x30 &&
      bytes[5] === 0x31 &&
      bytes[6] === 0x30 &&
      bytes[7] === 0x30
    );
  }

  async function buildCacheEntry(source: any, strict: boolean): Promise<FixiCacheEntry> {
    await FixiWasmRuntime.init();
    const sourceBytes = await readSourceBytes(source);
    const decoded = await maybeDecompress(sourceBytes);
    // The file is copied into WASM memory once per compliance mode and kept
    // there: later reads query the same parsed document.
    const document = FixiWasmRuntime.openDocument(decoded.bytes, strict);
    let summaryRaw: string;
    try {
      summaryRaw = document.summaryJson();
    } catch (error) {
      document.close();
      throw error;
    }
    const isXisf = isXisfBytes(decoded.bytes);
    const vfile = FixiRustAdapterVfs.registerSourceFile(source, decoded.bytes);

    return {
      source,
      sourceName: FixiRustAdapterShared.sourceName(source),
      bytes: decoded.bytes,
      summary: normalizeSummary(summaryRaw),
      compression: decoded.compression,
      vfile,
      documents: strict ? { strict: document } : { compat: document }
    };
  }

  /** The cached WASM document for this compliance mode, opened on first use. */
  export function getDocument(cache: FixiCacheEntry, strict: boolean): FixiWasmRuntime.WasmDocument {
    const key = strict ? "strict" : "compat";
    let document = cache.documents[key];
    if (!document || !document.isOpen) {
      document = FixiWasmRuntime.openDocument(cache.bytes, strict);
      cache.documents[key] = document;
    }
    return document;
  }

  function closeDocuments(cache: FixiCacheEntry | undefined): void {
    if (!cache || !cache.documents) {
      return;
    }
    for (const key of ["strict", "compat"] as const) {
      const document = cache.documents[key];
      if (document) {
        document.close();
      }
    }
    cache.documents = {};
  }

  export async function getCacheEntry(source: any, strict: boolean): Promise<FixiCacheEntry> {
    if (source && typeof source === "object") {
      const cached = FixiRustAdapterShared.objectCache.get(source);
      if (cached) {
        return cached;
      }
      const entry = await buildCacheEntry(source, strict);
      FixiRustAdapterShared.objectCache.set(source, entry);
      return entry;
    }

    if (typeof source === "string") {
      const key = source;
      const cached = FixiRustAdapterShared.stringCache.get(key);
      if (cached) {
        return cached;
      }
      const entry = await buildCacheEntry(source, strict);
      FixiRustAdapterShared.stringCache.set(key, entry);
      return entry;
    }

    return buildCacheEntry(source, strict);
  }

  export function clearSourceCache(source: any): void {
    let cached: FixiCacheEntry | undefined;
    if (!source) {
      return;
    }
    if (typeof source === "object") {
      cached = FixiRustAdapterShared.objectCache.get(source);
      FixiRustAdapterShared.objectCache.delete(source);
      closeDocuments(cached);
      FixiRustAdapterVfs.removeSourceFile(cached && cached.vfile);
      return;
    }
    if (typeof source === "string") {
      cached = FixiRustAdapterShared.stringCache.get(source);
      FixiRustAdapterShared.stringCache.delete(source);
      closeDocuments(cached);
      FixiRustAdapterVfs.removeSourceFile(cached && cached.vfile);
    }
  }
}
