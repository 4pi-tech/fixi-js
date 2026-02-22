namespace FixiRustAdapterShared {
  export const objectCache = new WeakMap<object, FixiCacheEntry>();
  export const stringCache = new Map<string, FixiCacheEntry>();

  export function toFiniteNumber(value: any, fallback: number): number {
    const n = Number(value);
    if (Number.isFinite(n)) {
      return n;
    }
    return fallback;
  }

  export function clampInteger(value: number, min: number, max: number): number {
    const n = Math.trunc(value);
    if (n < min) {
      return min;
    }
    if (n > max) {
      return max;
    }
    return n;
  }

  export function rootFixi(): any {
    return (globalThis as any).Fixi || {};
  }

  export function normalizeComplianceMode(mode: any): FixiComplianceMode {
    return String(mode || "").toLowerCase() === "strict" ? "strict" : "compat";
  }

  export function isTypedArrayView(value: any): boolean {
    return typeof ArrayBuffer !== "undefined" && ArrayBuffer.isView(value);
  }

  export function isBlobLike(value: any): boolean {
    return typeof Blob !== "undefined" && value instanceof Blob;
  }

  export function nodeRequire(): any {
    if (typeof require === "function") {
      return require;
    }
    return (globalThis as any).require;
  }

  export function sourceName(source: any): string {
    if (typeof source === "string") {
      return source;
    }
    if (source && typeof source.name === "string" && source.name) {
      return source.name;
    }
    return "memory.fits";
  }

  export function reportError(adapter: any, error: any): never {
    const message = error && error.message ? error.message : String(error);
    if (adapter && adapter.options && typeof adapter.options.error === "function") {
      adapter.options.error(message);
    }
    throw new Error(message);
  }

  export function toNumberMaybe(value: any): number | null {
    if (value === undefined || value === null || value === "") {
      return null;
    }

    const n = Number(value);
    if (Number.isFinite(n)) {
      return n;
    }

    return null;
  }

  export function normalizeOptions(options: any): FixiRequestOptions {
    const fixi = rootFixi();
    if (fixi && typeof fixi.normalizeRequestOptions === "function") {
      return fixi.normalizeRequestOptions(options || {});
    }
    return options || {};
  }
}
