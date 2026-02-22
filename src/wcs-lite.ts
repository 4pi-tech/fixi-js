namespace FixiWcsLite {
  interface WcsContext {
    id: number;
    header: Record<string, any>;
    crval1: number;
    crval2: number;
    crpix1: number;
    crpix2: number;
    cd11: number;
    cd12: number;
    cd21: number;
    cd22: number;
    ctype1: string;
    ctype2: string;
    ptype: string;
    radecsys: string;
    system: string;
    units: "degrees" | "sexagesimal";
  }

  const contexts = new Map<number, WcsContext>();
  let nextId = 1;
  let lastDelim = ":";

  function isFiniteNumber(value: any): boolean {
    return typeof value === "number" && Number.isFinite(value);
  }

  function toFiniteNumber(value: any, fallback: number): number {
    const n = Number(value);
    if (Number.isFinite(n)) {
      return n;
    }
    return fallback;
  }

  function parseCards(raw: string): string[] {
    const text = String(raw || "");
    if (!text) {
      return [];
    }

    if (text.indexOf("\n") >= 0 || text.indexOf("\r") >= 0) {
      return text
        .replace(/\r/g, "")
        .split("\n")
        .map((line) => String(line || "").slice(0, 80))
        .filter((line) => !!line);
    }

    const cards: string[] = [];
    for (let i = 0; i < text.length; i += 80) {
      cards.push(text.slice(i, i + 80));
    }
    return cards;
  }

  function parseQuotedValue(raw: string): string {
    const text = String(raw || "");
    let i = 1;
    let out = "";
    while (i < text.length) {
      const c = text.charAt(i);
      if (c === "'") {
        if (text.charAt(i + 1) === "'") {
          out += "'";
          i += 2;
          continue;
        }
        break;
      }
      out += c;
      i += 1;
    }
    return out.trimEnd();
  }

  function splitValueAndComment(raw: string): string {
    const text = String(raw || "");
    const slash = text.indexOf("/");
    if (slash >= 0) {
      return text.slice(0, slash);
    }
    return text;
  }

  function parseCardValue(raw: string): any {
    const trimmed = String(raw || "").trimStart();
    if (!trimmed) {
      return undefined;
    }

    if (trimmed.charAt(0) === "'") {
      return parseQuotedValue(trimmed);
    }

    const valueRaw = splitValueAndComment(trimmed).trim();
    if (!valueRaw) {
      return undefined;
    }

    if (valueRaw === "T") {
      return true;
    }
    if (valueRaw === "F") {
      return false;
    }

    const asInt = Number.parseInt(valueRaw, 10);
    if (String(asInt) === valueRaw) {
      return asInt;
    }

    const normalized = valueRaw.replace(/[dD]/g, "E");
    const asFloat = Number(normalized);
    if (Number.isFinite(asFloat)) {
      return asFloat;
    }

    return valueRaw;
  }

  function parseHeader(raw: string): Record<string, any> {
    const header: Record<string, any> = {};
    const cards = parseCards(raw);
    let historyCount = 0;
    let commentCount = 0;

    for (let i = 0; i < cards.length; i += 1) {
      const card = cards[i] || "";
      const key = card.slice(0, 8).trim();
      if (!key) {
        continue;
      }
      if (key === "END") {
        break;
      }

      if (key === "HISTORY") {
        header["HISTORY__" + historyCount] = card.slice(8).trim();
        historyCount += 1;
        continue;
      }
      if (key === "COMMENT") {
        header["COMMENT__" + commentCount] = card.slice(8).trim();
        commentCount += 1;
        continue;
      }

      if (card.charAt(8) !== "=") {
        continue;
      }

      const value = parseCardValue(card.slice(10));
      if (value !== undefined) {
        header[key] = value;
      }
    }

    return header;
  }

  function parseSexagesimalString(text: string): number {
    const trimmed = String(text || "").trim();
    if (!trimmed) {
      return NaN;
    }

    let sign = 1;
    let work = trimmed;
    if (work.charAt(0) === "-") {
      sign = -1;
      work = work.slice(1);
    } else if (work.charAt(0) === "+") {
      work = work.slice(1);
    }

    const tokens = work
      .replace(/[hHdDmMsS]/g, ":")
      .split(/[:\s]+/)
      .map((v) => v.trim())
      .filter((v) => !!v);

    if (!tokens.length) {
      return NaN;
    }

    const a = Math.abs(Number(tokens[0] || 0));
    const b = Math.abs(Number(tokens[1] || 0));
    const c = Math.abs(Number(tokens[2] || 0));

    if (!Number.isFinite(a) || !Number.isFinite(b) || !Number.isFinite(c)) {
      return NaN;
    }

    return sign * (a + b / 60 + c / 3600);
  }

  function toSexagesimal(value: number, precision: number, withSign: boolean): string {
    const prec = Number.isFinite(precision) ? Math.max(0, Math.trunc(precision)) : 3;
    let v = Number(value);
    if (!Number.isFinite(v)) {
      return "0:00:00";
    }

    const neg = v < 0;
    v = Math.abs(v);

    const hh = Math.floor(v);
    const mmf = (v - hh) * 60;
    const mm = Math.floor(mmf);
    const ss = (mmf - mm) * 60;

    let s = String(hh).padStart(2, "0") + ":" + String(mm).padStart(2, "0") + ":" + ss.toFixed(prec).padStart(2 + (prec ? prec + 1 : 0), "0");

    if (withSign && (neg || value < 0)) {
      s = "-" + s;
    }

    return s;
  }

  function toSystemName(system: string): string {
    const s = String(system || "").trim().toLowerCase();
    switch (s) {
      case "galactic":
      case "ecliptic":
      case "linear":
        return s;
      case "fk4":
      case "fk5":
      case "icrs":
        return s.toUpperCase();
      default:
        return "FK5";
    }
  }

  function parsePtype(ctype1: string): string {
    const s = String(ctype1 || "");
    const idx = s.indexOf("---");
    if (idx >= 0 && idx + 3 < s.length) {
      return s.slice(idx + 3).trim().toUpperCase();
    }
    return "LINEAR";
  }

  function buildContext(header: Record<string, any>): WcsContext | null {
    const crval1 = toFiniteNumber(header.CRVAL1, NaN);
    const crval2 = toFiniteNumber(header.CRVAL2, NaN);
    const crpix1 = toFiniteNumber(header.CRPIX1, NaN);
    const crpix2 = toFiniteNumber(header.CRPIX2, NaN);

    if (!isFiniteNumber(crval1) || !isFiniteNumber(crval2) || !isFiniteNumber(crpix1) || !isFiniteNumber(crpix2)) {
      return null;
    }

    let cd11 = toFiniteNumber(header.CD1_1, NaN);
    let cd12 = toFiniteNumber(header.CD1_2, NaN);
    let cd21 = toFiniteNumber(header.CD2_1, NaN);
    let cd22 = toFiniteNumber(header.CD2_2, NaN);

    if (!isFiniteNumber(cd11) || !isFiniteNumber(cd12) || !isFiniteNumber(cd21) || !isFiniteNumber(cd22)) {
      const cdelt1 = toFiniteNumber(header.CDELT1, 1);
      const cdelt2 = toFiniteNumber(header.CDELT2, 1);
      const crot = toFiniteNumber(header.CROTA2, 0) * (Math.PI / 180);
      const cosr = Math.cos(crot);
      const sinr = Math.sin(crot);
      cd11 = cdelt1 * cosr;
      cd12 = -cdelt2 * sinr;
      cd21 = cdelt1 * sinr;
      cd22 = cdelt2 * cosr;
    }

    const ctype1 = String(header.CTYPE1 || "RA---TAN");
    const ctype2 = String(header.CTYPE2 || "DEC--TAN");
    const radecsys = String(header.RADECSYS || header.RADESYS || "FK5");
    const ptype = parsePtype(ctype1);

    const id = nextId;
    nextId += 1;

    return {
      id,
      header,
      crval1,
      crval2,
      crpix1,
      crpix2,
      cd11,
      cd12,
      cd21,
      cd22,
      ctype1,
      ctype2,
      ptype,
      radecsys,
      system: toSystemName(radecsys),
      units: "sexagesimal"
    };
  }

  function getContext(id: number): WcsContext | null {
    const n = Math.trunc(Number(id));
    if (!Number.isFinite(n) || n <= 0) {
      return null;
    }
    return contexts.get(n) || null;
  }

  function formatPix2Wcs(ctx: WcsContext, lon: number, lat: number): string {
    const sys = toSystemName(ctx.system);
    let a: string;
    let b: string;

    if (ctx.units === "degrees" || sys === "galactic" || sys === "ecliptic" || sys === "linear") {
      a = lon.toFixed(6);
      b = lat.toFixed(6);
    } else {
      a = toSexagesimal(lon / 15, 3, false);
      b = toSexagesimal(lat, 3, true);
    }

    return a + " " + b + " " + sys;
  }

  export function initwcs(headerText: any, _hlen?: number): number {
    if (typeof headerText !== "string") {
      return 0;
    }

    const header = parseHeader(headerText);
    const ctx = buildContext(header);
    if (!ctx) {
      return 0;
    }

    contexts.set(ctx.id, ctx);
    return ctx.id;
  }

  export function freewcs(id: number): number {
    const n = Math.trunc(Number(id));
    if (!Number.isFinite(n) || n <= 0) {
      return 0;
    }
    contexts.delete(n);
    return n;
  }

  export function wcsinfo(id: number): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    const cdelt1 = Math.hypot(ctx.cd11, ctx.cd21);
    const cdelt2 = Math.hypot(ctx.cd12, ctx.cd22);
    const crot = Math.atan2(ctx.cd21, ctx.cd11) * (180 / Math.PI);

    return JSON.stringify({
      crval1: ctx.crval1,
      crval2: ctx.crval2,
      crpix1: ctx.crpix1,
      crpix2: ctx.crpix2,
      cdelt1,
      cdelt2,
      crot,
      ctype1: ctx.ctype1,
      ctype2: ctx.ctype2,
      ptype: ctx.ptype,
      radecsys: toSystemName(ctx.radecsys)
    });
  }

  export function wcssys(id: number, system?: string): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    if (system && String(system).trim()) {
      ctx.system = toSystemName(system);
      if (ctx.system === "linear") {
        ctx.units = "degrees";
      }
    }

    return toSystemName(ctx.system);
  }

  export function wcsunits(id: number, units?: string): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    if (ctx.system === "linear") {
      ctx.units = "degrees";
      return "degrees";
    }

    if (units && String(units).trim()) {
      const u = String(units).trim().toLowerCase();
      ctx.units = u === "degrees" ? "degrees" : "sexagesimal";
    }

    return ctx.units;
  }

  export function pix2wcs(id: number, xpix: number, ypix: number): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    const x = Number(xpix);
    const y = Number(ypix);
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
      return null;
    }

    const dx = x - ctx.crpix1;
    const dy = y - ctx.crpix2;
    const lon = ctx.crval1 + ctx.cd11 * dx + ctx.cd12 * dy;
    const lat = ctx.crval2 + ctx.cd21 * dx + ctx.cd22 * dy;

    return formatPix2Wcs(ctx, lon, lat);
  }

  export function wcs2pix(id: number, lon: number, lat: number): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    const ra = Number(lon);
    const dec = Number(lat);
    if (!Number.isFinite(ra) || !Number.isFinite(dec)) {
      return null;
    }

    const det = ctx.cd11 * ctx.cd22 - ctx.cd12 * ctx.cd21;
    if (!Number.isFinite(det) || Math.abs(det) < 1.0e-20) {
      return null;
    }

    const dx = ra - ctx.crval1;
    const dy = dec - ctx.crval2;

    const xoff = (ctx.cd22 * dx - ctx.cd12 * dy) / det;
    const yoff = (-ctx.cd21 * dx + ctx.cd11 * dy) / det;

    const xpix = ctx.crpix1 + xoff;
    const ypix = ctx.crpix2 + yoff;

    return xpix.toFixed(6) + " " + ypix.toFixed(6);
  }

  export function reg2wcs(_id: number, regstr: string): string {
    return String(regstr || "");
  }

  export function saostrtod(value: any): number {
    const text = String(value || "").trim();
    if (!text) {
      lastDelim = ":";
      return 0;
    }

    if (/r$/i.test(text)) {
      const base = Number(text.slice(0, -1));
      lastDelim = "r";
      return Number.isFinite(base) ? base : NaN;
    }

    if (text.indexOf(":") >= 0) {
      lastDelim = ":";
      return parseSexagesimalString(text);
    }

    if (/[hH]/.test(text)) {
      lastDelim = "h";
      return parseSexagesimalString(text);
    }

    if (/[dD]/.test(text)) {
      lastDelim = "d";
      return parseSexagesimalString(text);
    }

    if (text.indexOf("\"") >= 0) {
      lastDelim = "\"";
    } else if (text.indexOf("'") >= 0) {
      lastDelim = "'";
    } else {
      lastDelim = ":";
    }

    const n = Number(text.replace(/["']/g, ""));
    return Number.isFinite(n) ? n : NaN;
  }

  export function saodtostr(value: number, vtype: string, prec: number): string {
    const type = String(vtype || ":").charAt(0) || ":";
    const precision = Number.isFinite(Number(prec)) ? Math.max(0, Math.trunc(Number(prec))) : 3;
    const v = Number(value);

    if (!Number.isFinite(v)) {
      return "0";
    }

    if (type === ":") {
      return toSexagesimal(v, precision, v < 0);
    }

    if (type === "h") {
      const base = toSexagesimal(v, precision, v < 0);
      const arr = base.split(":");
      return arr[0] + "h" + (arr[1] || "00") + "m" + (arr[2] || "00") + "s";
    }

    if (type === "d") {
      const base = toSexagesimal(v, precision, v < 0);
      const arr = base.split(":");
      return arr[0] + "d" + (arr[1] || "00") + "m" + (arr[2] || "00") + "s";
    }

    return v.toFixed(precision);
  }

  export function saodtype(): number {
    return String(lastDelim || ":").charCodeAt(0);
  }
}
