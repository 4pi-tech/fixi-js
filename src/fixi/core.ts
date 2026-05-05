namespace FixiCore {
  export function initialize(Fixi: any): void {
    Fixi.NAME = "Fixi";
    Fixi.VERSION = "0.4.1";

    Fixi.BACKENDS = {
      RUST_WASM: "rust-wasm",
      XISF: "xisf"
    };

    Fixi.COMPLIANCE_MODES = {
      STRICT: "strict",
      COMPAT: "compat"
    };
    Fixi.compressionDecoders = Object.create(null);
  }

  export function hasOwn(obj: any, key: string): boolean {
    return Object.prototype.hasOwnProperty.call(obj, key);
  }

  export function isNumber(value: any): boolean {
    return typeof value === "number" && Number.isFinite(value);
  }

  export function toNumber(value: any): number | null {
    if (isNumber(value)) {
      return value;
    }

    if (value === null || value === undefined || value === "") {
      return null;
    }

    const n = Number(value);
    return Number.isFinite(n) ? n : null;
  }

  export function cloneShallow(obj: any): any {
    if (!obj || typeof obj !== "object") {
      return {};
    }

    return Object.assign({}, obj);
  }

  export function setIfDefined(target: any, key: string, value: any): void {
    if (value !== undefined && value !== null) {
      target[key] = value;
    }
  }

  export function normalizeComplianceMode(Fixi: any, mode: any): FixiComplianceMode {
    const normalized = String(mode || "").toLowerCase();
    if (normalized === Fixi.COMPLIANCE_MODES.STRICT) {
      return Fixi.COMPLIANCE_MODES.STRICT;
    }

    return Fixi.COMPLIANCE_MODES.COMPAT;
  }

  export function normalizeCompressionName(name: any): string {
    return String(name || "").trim().toLowerCase();
  }

  export function raiseComplianceError(adapter: any, message: string): never {
    if (adapter && adapter.options && typeof adapter.options.error === "function") {
      adapter.options.error(message);
    }

    throw new Error(message);
  }

  export function getHeader(hdu: any): Record<string, any> | null {
    if (!hdu || typeof hdu !== "object") {
      return null;
    }

    if (hdu.head && typeof hdu.head === "object") {
      return hdu.head;
    }

    if (hdu.header && typeof hdu.header === "object") {
      return hdu.header;
    }

    if (hdu.filehead && typeof hdu.filehead === "object") {
      return hdu.filehead;
    }

    return null;
  }

  export function validateBitpix(bitpix: number): boolean {
    return (
      bitpix === 8 ||
      bitpix === 16 ||
      bitpix === 32 ||
      bitpix === 64 ||
      bitpix === -32 ||
      bitpix === -64
    );
  }

  export function getAxisDimension(axis: any[], i: number): number | null {
    if (!Array.isArray(axis)) {
      return null;
    }

    if (axis[i] !== undefined) {
      return toNumber(axis[i]);
    }

    if (axis[i - 1] !== undefined) {
      return toNumber(axis[i - 1]);
    }

    return null;
  }
}
