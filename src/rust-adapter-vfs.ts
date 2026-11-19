namespace FixiRustAdapterVfs {
  const files = new Map<string, Uint8Array>();
  let nextFileId = 1;

  function textEncoder(): TextEncoder {
    return new TextEncoder();
  }

  function textDecoder(): TextDecoder {
    return new TextDecoder("utf-8");
  }

  function normalizeName(name: any): string {
    return String(name || "").trim();
  }

  function sanitizeBaseName(name: string): string {
    const trimmed = name.trim();
    if (!trimmed) {
      return "memory.fits";
    }
    const base = trimmed.split(/[\\/]/).pop() || trimmed;
    return base.replace(/[^A-Za-z0-9._-]+/g, "_");
  }

  function asBytes(data: any): Uint8Array {
    if (data instanceof Uint8Array) {
      const copy = new Uint8Array(data.length);
      copy.set(data);
      return copy;
    }
    if (data instanceof ArrayBuffer) {
      return new Uint8Array(data.slice(0));
    }
    if (FixiRustAdapterShared.isTypedArrayView(data)) {
      const view = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
      const copy = new Uint8Array(view.length);
      copy.set(view);
      return copy;
    }
    if (typeof data === "string") {
      return textEncoder().encode(data);
    }
    throw new Error("unsupported vfile payload type");
  }

  function readNodeFileBytes(name: string): Uint8Array | null {
    const req = FixiRustAdapterShared.nodeRequire();
    if (!req) {
      return null;
    }

    try {
      const fs = req("node:fs");
      if (!fs || typeof fs.existsSync !== "function" || !fs.existsSync(name)) {
        return null;
      }
      const out: Uint8Array = fs.readFileSync(name);
      return new Uint8Array(out.buffer, out.byteOffset, out.byteLength);
    } catch (_error) {
      return null;
    }
  }

  function readFileBytes(name: string): Uint8Array | null {
    const key = normalizeName(name);
    if (!key) {
      return null;
    }
    const inMemory = files.get(key);
    if (inMemory) {
      return inMemory;
    }
    return readNodeFileBytes(key);
  }

  function hduType(hdu: FixiHduSummary): string {
    switch (String(hdu.kind || "")) {
      case "image":
      case "compressed-image":
        return "image";
      case "bintable":
        return "bintable";
      case "table":
        return "atable";
      default:
        return "other";
    }
  }

  export function registerSourceFile(source: any, bytes: Uint8Array): string {
    const preferred = sanitizeBaseName(FixiRustAdapterShared.sourceName(source) || "memory.fits");
    let name = preferred;
    if (files.has(name)) {
      name = `fixi_${nextFileId}_${preferred}`;
      nextFileId += 1;
    } else if (!name || name === "memory.fits") {
      name = `fixi_${nextFileId}_memory.fits`;
      nextFileId += 1;
    }
    files.set(name, asBytes(bytes));
    return name;
  }

  export function removeSourceFile(name: string | undefined): void {
    const key = normalizeName(name);
    if (!key) {
      return;
    }
    files.delete(key);
  }

  export function vfile(name: any, data: any): string {
    const key = normalizeName(name);
    if (!key) {
      throw new Error("vfile() requires a file name");
    }
    files.set(key, asBytes(data));
    return key;
  }

  export function vread(name: any, mode?: any): any {
    const bytes = readFileBytes(name);
    if (!bytes) {
      return null;
    }
    if (String(mode || "").toLowerCase() === "binary") {
      return bytes;
    }
    return textDecoder().decode(bytes);
  }

  export function vunlink(name: any): number {
    const key = normalizeName(name);
    if (!key) {
      return 0;
    }
    if (files.has(key)) {
      files.delete(key);
      return 1;
    }
    return 0;
  }

  export function vsize(name: any): number {
    const bytes = readFileBytes(name);
    return bytes ? bytes.length : -1;
  }

  export function vmount(_mount: any, _target: any): number {
    return 1;
  }

  export function listhdu(name: any): string | null {
    const bytes = readFileBytes(name);
    if (!bytes || !bytes.length) {
      return null;
    }
    let parsed: FixiHduSummary[];
    try {
      parsed = JSON.parse(FixiWasmRuntime.parseSummary(bytes, false)).hdus || [];
    } catch (_error) {
      return null;
    }
    const hdus = parsed.map((hdu) => ({
      hdu: hdu.index,
      name: hdu.extname || null,
      type: hduType(hdu),
      naxis: hdu.naxis || 0
    }));
    return JSON.stringify(hdus);
  }
}
