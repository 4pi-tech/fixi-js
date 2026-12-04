namespace FixiWcsLite {
  // ---------------------------------------------------------------------
  // Celestial WCS (FITS WCS papers I and II, Calabretta & Greisen 2002):
  // every projection WCSLIB knows (wcs-projections.ts) with its PV
  // parameters and reference point; SIP (Shupe et al. 2005), TPV and IRAF's
  // TNX / ZPX distortions (wcs-distortions.ts); conversions between
  // ICRS/FK5, galactic and ecliptic coordinates. A celestial header this
  // cannot read exactly (an unknown projection or distortion, -TAB…) gets
  // no WCS (initwcs returns 0): no coordinates rather than wrong ones.
  // Axes that are not celestial (no CTYPE, LINEAR, X…) keep the linear
  // transform, labelled "linear".
  // ---------------------------------------------------------------------

  const D2R = Math.PI / 180;
  const R2D = 180 / Math.PI;

  type Frame = "ICRS" | "FK5" | "FK4" | "galactic" | "ecliptic";
  type Poly = number[][];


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
    /** Output system: what pix2wcs writes and wcs2pix reads. */
    system: string;
    units: "degrees" | "sexagesimal";
    /** Celestial axes; false: linear transform only. */
    celestial: boolean;
    /** The header's own frame, and its equinox (FK4 / FK5). */
    frame: Frame | null;
    equinox: number;
    /** Axis 1 is latitude (swapped axes). */
    swapped: boolean;
    /** Celestial longitude / latitude of the native pole, degrees. */
    alphaP: number;
    deltaP: number;
    phiP: number;
    /** The projection (celestial axes only). */
    proj: FixiWcsProjections.Projection | null;
    sip: { a: Poly | null; b: Poly | null; ap: Poly | null; bp: Poly | null } | null;
    /** TPV, TNX or ZPX: on intermediate world coordinates. */
    distortion: FixiWcsDistortions.Distortion | null;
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
        return "";
    }
  }

  function str(h: Record<string, any>, key: string): string {
    const v = h[key];
    return typeof v === "string" ? v.trim().toUpperCase() : "";
  }

  function num(h: Record<string, any>, key: string): number | undefined {
    const v = h[key];
    if (typeof v === "number" && Number.isFinite(v)) {
      return v;
    }
    if (typeof v === "string" && v.trim() !== "") {
      const n = Number(v.trim().replace(/[dD]/, "E"));
      if (Number.isFinite(n)) {
        return n;
      }
    }
    return undefined;
  }

  function celestialKind(ctype: string): "lon" | "lat" | null {
    if (/^(RA--|GLON|ELON)/.test(ctype)) {
      return "lon";
    }
    if (/^(DEC-|GLAT|ELAT)/.test(ctype)) {
      return "lat";
    }
    return null;
  }

  function frameOfCtype(ctype: string, header: Record<string, any>): { frame: Frame; equinox: number } {
    if (/^G/.test(ctype)) {
      return { frame: "galactic", equinox: 2000 };
    }
    if (/^E/.test(ctype)) {
      return { frame: "ecliptic", equinox: 2000 };
    }
    const radesys = str(header, "RADESYS") || str(header, "RADECSYS");
    const equinox = num(header, "EQUINOX") ?? num(header, "EPOCH");
    if (radesys === "ICRS") {
      return { frame: "ICRS", equinox: 2000 };
    }
    if (radesys === "FK4" || radesys === "FK4-NO-E" || (!radesys && equinox !== undefined && equinox < 1984)) {
      return { frame: "FK4", equinox: equinox ?? 1950 };
    }
    if (radesys === "FK5" || equinox !== undefined) {
      return { frame: "FK5", equinox: equinox ?? 2000 };
    }
    // Neither RADESYS nor EQUINOX: ICRS (paper II, §3.1).
    return { frame: "ICRS", equinox: 2000 };
  }

  function readPoly(h: Record<string, any>, prefix: string): Poly | null {
    const order = num(h, prefix + "_ORDER");
    if (order === undefined || order < 1 || order > 9) {
      return null;
    }
    const n = Math.round(order);
    const poly: Poly = [];
    let any = false;
    for (let p = 0; p <= n; p += 1) {
      poly.push(new Array(n + 1).fill(0));
      for (let q = 0; q <= n - p; q += 1) {
        const c = num(h, prefix + "_" + p + "_" + q);
        if (c !== undefined) {
          poly[p][q] = c;
          any = true;
        }
      }
    }
    return any ? poly : null;
  }

  function evalPoly(poly: Poly, u: number, v: number): number {
    let sum = 0;
    let up = 1;
    for (let p = 0; p < poly.length; p += 1) {
      let vq = 1;
      const row = poly[p];
      for (let q = 0; q < row.length - p; q += 1) {
        if (row[q] !== 0) {
          sum += row[q] * up * vq;
        }
        vq *= v;
      }
      up *= u;
    }
    return sum;
  }

  // --- native <-> celestial spherical rotation (paper II, eqs 2 and 5) ----

  // Latitudes from atan2 of the whole vector, not asin of its z: exact near
  // the poles, where the reference point of a zenithal projection lies.
  function nativeToCelestial(ctx: WcsContext, phi: number, theta: number): [number, number] {
    const t = theta * D2R;
    const dphi = (phi - ctx.phiP) * D2R;
    const dp = ctx.deltaP * D2R;
    const z = Math.sin(t) * Math.sin(dp) + Math.cos(t) * Math.cos(dp) * Math.cos(dphi);
    const a = -Math.cos(t) * Math.sin(dphi);
    const b = Math.sin(t) * Math.cos(dp) - Math.cos(t) * Math.sin(dp) * Math.cos(dphi);
    const lat = Math.atan2(z, Math.hypot(a, b)) * R2D;
    const lon = ctx.alphaP + Math.atan2(a, b) * R2D;
    return [((lon % 360) + 360) % 360, lat];
  }

  function celestialToNative(ctx: WcsContext, lon: number, lat: number): [number, number] {
    const d = lat * D2R;
    const da = (lon - ctx.alphaP) * D2R;
    const dp = ctx.deltaP * D2R;
    const z = Math.sin(d) * Math.sin(dp) + Math.cos(d) * Math.cos(dp) * Math.cos(da);
    const a = -Math.cos(d) * Math.sin(da);
    const b = Math.sin(d) * Math.cos(dp) - Math.cos(d) * Math.sin(dp) * Math.cos(da);
    const theta = Math.atan2(z, Math.hypot(a, b)) * R2D;
    const phi = ctx.phiP + Math.atan2(a, b) * R2D;
    return [phi, theta];
  }

  /** Celestial coordinates of the native pole (paper II, §2.4, eqs 8 to 11). */
  function nativePole(lon0: number, lat0: number, phi0: number, theta0: number, phiP: number, latpole: number): [number, number] | null {
    if (theta0 === 90) {
      return [lon0, lat0];
    }
    const dphi = (phiP - phi0) * D2R;
    const t0 = theta0 * D2R;
    const d0 = lat0 * D2R;
    const base = Math.atan2(Math.sin(t0), Math.cos(t0) * Math.cos(dphi)) * R2D;
    const denom = Math.sqrt(1 - Math.cos(t0) ** 2 * Math.sin(dphi) ** 2);
    const ratio = denom === 0 ? NaN : Math.sin(d0) / denom;
    if (!(Math.abs(ratio) <= 1 + 1e-12)) {
      return null;
    }
    const spread = Math.acos(Math.max(-1, Math.min(1, ratio))) * R2D;
    const candidates = [base + spread, base - spread].filter((v) => v >= -90 - 1e-9 && v <= 90 + 1e-9);
    if (!candidates.length) {
      return null;
    }
    candidates.sort((a, b) => Math.abs(a - latpole) - Math.abs(b - latpole));
    const deltaP = Math.max(-90, Math.min(90, candidates[0]));
    let alphaP: number;
    if (Math.abs(deltaP - 90) < 1e-12) {
      alphaP = lon0 + phiP - phi0 - 180;
    } else if (Math.abs(deltaP + 90) < 1e-12) {
      alphaP = lon0 - phiP + phi0;
    } else {
      const dp = deltaP * D2R;
      alphaP = lon0 - Math.atan2(
        Math.sin(dphi) * Math.cos(t0) / Math.cos(d0),
        (Math.sin(t0) - Math.sin(dp) * Math.sin(d0)) / (Math.cos(dp) * Math.cos(d0))
      ) * R2D;
    }
    return [alphaP, deltaP];
  }

  // --- frames: ICRS (≈ FK5 J2000, within 0.02″), galactic, ecliptic -------

  type Mat = number[][];

  const GALACTIC: Mat = [
    [-0.0548755604162154, -0.8734370902348850, -0.4838350155487132],
    [0.4941094278755837, -0.4448296299600112, 0.7469822444972189],
    [-0.8676661490190047, -0.1980763734312015, 0.4559837761750669]
  ];
  const EPS = 23.4392911 * D2R;
  const ECLIPTIC: Mat = [
    [1, 0, 0],
    [0, Math.cos(EPS), Math.sin(EPS)],
    [0, -Math.sin(EPS), Math.cos(EPS)]
  ];

  function mul(m: Mat, v: number[]): number[] {
    return [
      m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
      m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
      m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2]
    ];
  }

  function transpose(m: Mat): Mat {
    return [0, 1, 2].map((i) => [m[0][i], m[1][i], m[2][i]]);
  }

  /** IAU 1976 precession matrix, mean equator and equinox of J2000 -> of Julian epoch `to`. */
  function precession(to: number): Mat {
    const t = (to - 2000) / 100;
    const as = D2R / 3600;
    const zeta = (2306.2181 * t + 0.30188 * t * t + 0.017998 * t * t * t) * as;
    const z = (2306.2181 * t + 1.09468 * t * t + 0.018203 * t * t * t) * as;
    const theta = (2004.3109 * t - 0.42665 * t * t - 0.041833 * t * t * t) * as;
    const [cz, sz, cZ, sZ, ct, st] = [Math.cos(zeta), Math.sin(zeta), Math.cos(z), Math.sin(z), Math.cos(theta), Math.sin(theta)];
    return [
      [cZ * ct * cz - sZ * sz, -cZ * ct * sz - sZ * cz, -cZ * st],
      [sZ * ct * cz + cZ * sz, -sZ * ct * sz + cZ * cz, -sZ * st],
      [st * cz, -st * sz, ct]
    ];
  }

  /** Rotation from a frame to ICRS; null when it cannot be done exactly here (FK4). */
  function toIcrs(frame: Frame, equinox: number): Mat | null {
    switch (frame) {
      case "ICRS":
        return null;
      case "FK5":
        return equinox === 2000 ? null : transpose(precession(equinox));
      case "galactic":
        return transpose(GALACTIC);
      case "ecliptic":
        return transpose(ECLIPTIC);
      default:
        return null;
    }
  }

  function vec(lon: number, lat: number): number[] {
    const a = lon * D2R;
    const d = lat * D2R;
    return [Math.cos(d) * Math.cos(a), Math.cos(d) * Math.sin(a), Math.sin(d)];
  }

  function sph(v: number[]): [number, number] {
    const lon = Math.atan2(v[1], v[0]) * R2D;
    return [((lon % 360) + 360) % 360, Math.asin(Math.max(-1, Math.min(1, v[2]))) * R2D];
  }

  function outputFrame(ctx: WcsContext): { frame: Frame; equinox: number } {
    switch (ctx.system) {
      case "galactic":
        return { frame: "galactic", equinox: 2000 };
      case "ecliptic":
        return { frame: "ecliptic", equinox: 2000 };
      case "ICRS":
        return { frame: "ICRS", equinox: 2000 };
      case "FK4":
        return { frame: "FK4", equinox: ctx.equinox };
      default:
        // FK5 in the header's equinox when the header is FK5, else J2000.
        return { frame: "FK5", equinox: ctx.frame === "FK5" ? ctx.equinox : 2000 };
    }
  }

  /** Can coordinates go from the header's frame to `system`? (FK4 only to itself.) */
  function convertible(ctx: WcsContext, system: string): boolean {
    if (!ctx.celestial) {
      return system === "linear";
    }
    if (system === "linear" || system === "") {
      return false;
    }
    return ctx.frame === "FK4" ? system === "FK4" : system !== "FK4";
  }

  /** (lon, lat) from frame `a` to frame `b`. */
  function convert(lon: number, lat: number, a: { frame: Frame; equinox: number }, b: { frame: Frame; equinox: number }): [number, number] {
    if (a.frame === b.frame && a.equinox === b.equinox) {
      return [lon, lat];
    }
    if ((a.frame === "ICRS" || (a.frame === "FK5" && a.equinox === 2000)) &&
        (b.frame === "ICRS" || (b.frame === "FK5" && b.equinox === 2000))) {
      return [lon, lat];
    }
    let v = vec(lon, lat);
    const toA = toIcrs(a.frame, a.equinox);
    if (toA) {
      v = mul(toA, v);
    }
    const toB = toIcrs(b.frame, b.equinox);
    if (toB) {
      v = mul(transpose(toB), v);
    }
    return sph(v);
  }

  // --- context ---------------------------------------------------------

  function parsePtype(ctype1: string): string {
    const s = String(ctype1 || "");
    const idx = s.indexOf("-");
    if (idx >= 0) {
      const code = s.slice(idx).replace(/^-+/, "").slice(0, 3).toUpperCase();
      if (code) {
        return code;
      }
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

    const ctype1 = String(header.CTYPE1 || "").trim().toUpperCase();
    const ctype2 = String(header.CTYPE2 || "").trim().toUpperCase();
    const kind1 = celestialKind(ctype1);
    const kind2 = celestialKind(ctype2);
    const celestial = !!kind1 && !!kind2;
    if ((kind1 || kind2) && (!celestial || kind1 === kind2)) {
      // One celestial axis without its pair, or two of the same kind.
      return null;
    }

    // Linear part: CD, else PC × CDELT, else CDELT with CROTA2.
    let cd11 = toFiniteNumber(header.CD1_1, NaN);
    let cd12 = toFiniteNumber(header.CD1_2, NaN);
    let cd21 = toFiniteNumber(header.CD2_1, NaN);
    let cd22 = toFiniteNumber(header.CD2_2, NaN);
    const anyCd = [cd11, cd12, cd21, cd22].some(isFiniteNumber);
    if (anyCd) {
      cd11 = isFiniteNumber(cd11) ? cd11 : 0;
      cd12 = isFiniteNumber(cd12) ? cd12 : 0;
      cd21 = isFiniteNumber(cd21) ? cd21 : 0;
      cd22 = isFiniteNumber(cd22) ? cd22 : 0;
    } else {
      const c1 = num(header, "CDELT1");
      const c2 = num(header, "CDELT2");
      if (celestial && (c1 === undefined || c2 === undefined)) {
        return null;
      }
      const cdelt1 = c1 ?? 1;
      const cdelt2 = c2 ?? 1;
      const pc = [num(header, "PC1_1"), num(header, "PC1_2"), num(header, "PC2_1"), num(header, "PC2_2")];
      if (pc.some((v) => v !== undefined)) {
        cd11 = (pc[0] ?? 1) * cdelt1;
        cd12 = (pc[1] ?? 0) * cdelt1;
        cd21 = (pc[2] ?? 0) * cdelt2;
        cd22 = (pc[3] ?? 1) * cdelt2;
      } else {
        const crot = toFiniteNumber(header.CROTA2, 0) * D2R;
        cd11 = cdelt1 * Math.cos(crot);
        cd12 = -cdelt2 * Math.sin(crot);
        cd21 = cdelt1 * Math.sin(crot);
        cd22 = cdelt2 * Math.cos(crot);
      }
    }
    const det = cd11 * cd22 - cd12 * cd21;
    if (!Number.isFinite(det) || Math.abs(det) < 1e-30) {
      return null;
    }

    let ptype = celestial ? parsePtype(ctype1) : "LINEAR";
    let frame: Frame | null = null;
    let equinox = 2000;
    let swapped = false;
    let alphaP = 0;
    let deltaP = 90;
    let phiP = 0;
    let proj: FixiWcsProjections.Projection | null = null;
    let sip: WcsContext["sip"] = null;
    let distortion: FixiWcsDistortions.Distortion | null = null;

    if (celestial) {
      if (parsePtype(ctype2) !== ptype) {
        return null;
      }
      // Distortions: -SIP is applied; any other suffix (-TAB…) is not.
      const suffix1 = ctype1.slice(8).replace(/^-/, "");
      const suffix2 = ctype2.slice(8).replace(/^-/, "");
      if ((suffix1 && suffix1 !== "SIP") || suffix2 !== suffix1) {
        return null;
      }
      if (suffix1 === "SIP") {
        sip = { a: readPoly(header, "A"), b: readPoly(header, "B"), ap: readPoly(header, "AP"), bp: readPoly(header, "BP") };
      }
      swapped = kind1 === "lat";
      const lonAxis = swapped ? 2 : 1;
      const latAxis = swapped ? 1 : 2;
      const lon0 = swapped ? crval2 : crval1;
      const lat0 = swapped ? crval1 : crval2;

      // TPV and TNX are TAN, ZPX is ZPN, with a distortion; their PV / WAT
      // cards are the distortion's, not the projection's.
      let base = ptype;
      let pv: FixiWcsProjections.Params = (m) => num(header, "PV" + latAxis + "_" + m);
      let refPv = true;
      if (ptype === "TPV") {
        base = "TAN";
        pv = () => undefined;
        refPv = false;
        distortion = FixiWcsDistortions.tpv(header);
      } else if (ptype === "TNX" || ptype === "ZPX") {
        const d = FixiWcsDistortions.iraf(header, ptype);
        if (d === "bad") {
          return null;
        }
        distortion = d;
        if (ptype === "TNX") {
          base = "TAN";
          pv = () => undefined;
        } else {
          base = "ZPN";
          const projp = FixiWcsDistortions.watProjp(header);
          pv = (m) => num(header, "PV" + latAxis + "_" + m) ?? projp[m];
        }
      }
      if (distortion && swapped) {
        return null;
      }

      // The reference point (PVj_1, PVj_2 of the longitude axis) and, in
      // their absence, LONPOLE / LATPOLE given as PVj_3 / PVj_4.
      const lonPv = (m: number) => refPv ? num(header, "PV" + lonAxis + "_" + m) : undefined;
      proj = FixiWcsProjections.create(base, pv, lat0, lonPv(1), lonPv(2));
      if (!proj) {
        return null;
      }
      const theta0 = proj.theta0;
      phiP = num(header, "LONPOLE") ?? lonPv(3) ?? (proj.phi0 + (lat0 >= theta0 ? 0 : 180));
      const latpole = num(header, "LATPOLE") ?? lonPv(4) ?? 90;
      const pole = nativePole(lon0, lat0, proj.phi0, theta0, phiP, latpole);
      if (!pole) {
        return null;
      }
      [alphaP, deltaP] = pole;
      const f = frameOfCtype(swapped ? ctype2 : ctype1, header);
      frame = f.frame;
      equinox = f.equinox;
    }

    const radecsys = celestial ? (frame as string) : "linear";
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
      system: celestial ? (frame as string) : "linear",
      units: celestial && (frame === "ICRS" || frame === "FK5" || frame === "FK4") ? "sexagesimal" : "degrees",
      celestial,
      frame,
      equinox,
      swapped,
      alphaP,
      deltaP,
      phiP,
      proj,
      sip,
      distortion
    };
  }

  function getContext(id: number): WcsContext | null {
    const n = Math.trunc(Number(id));
    if (!Number.isFinite(n) || n <= 0) {
      return null;
    }
    return contexts.get(n) || null;
  }

  /** Pixel -> world in the header's frame (or linear), degrees; null off the projection. */
  function pixToNative(ctx: WcsContext, x: number, y: number): [number, number] | null {
    let u = x - ctx.crpix1;
    let v = y - ctx.crpix2;
    if (ctx.sip && (ctx.sip.a || ctx.sip.b)) {
      const du = ctx.sip.a ? evalPoly(ctx.sip.a, u, v) : 0;
      const dv = ctx.sip.b ? evalPoly(ctx.sip.b, u, v) : 0;
      u += du;
      v += dv;
    }
    let ix = ctx.cd11 * u + ctx.cd12 * v;
    let iy = ctx.cd21 * u + ctx.cd22 * v;
    if (!ctx.celestial || !ctx.proj) {
      return [ctx.crval1 + ix, ctx.crval2 + iy];
    }
    if (ctx.distortion) {
      [ix, iy] = ctx.distortion.apply(ix, iy);
    }
    if (ctx.swapped) {
      [ix, iy] = [iy, ix];
    }
    const native = ctx.proj.inverse(ix, iy);
    return native ? nativeToCelestial(ctx, native[0], native[1]) : null;
  }

  /** World in the header's frame (or linear), degrees -> pixel; null on the hidden side. */
  function nativeToPix(ctx: WcsContext, lon: number, lat: number): [number, number] | null {
    let ix: number;
    let iy: number;
    if (!ctx.celestial) {
      ix = lon - ctx.crval1;
      iy = lat - ctx.crval2;
    } else {
      if (!ctx.proj) {
        return null;
      }
      const [phi, theta] = celestialToNative(ctx, lon, lat);
      const plane = ctx.proj.forward(phi, theta);
      if (!plane) {
        return null;
      }
      [ix, iy] = ctx.swapped ? [plane[1], plane[0]] : plane;
      if (ctx.distortion) {
        const d = ctx.distortion.invert(ix, iy);
        if (!d) {
          return null;
        }
        [ix, iy] = d;
      }
    }
    const det = ctx.cd11 * ctx.cd22 - ctx.cd12 * ctx.cd21;
    const up = (ctx.cd22 * ix - ctx.cd12 * iy) / det;
    const vp = (-ctx.cd21 * ix + ctx.cd11 * iy) / det;
    const sip = ctx.sip;
    if (!sip || (!sip.a && !sip.b)) {
      return [up + ctx.crpix1, vp + ctx.crpix2];
    }
    if (sip.ap || sip.bp) {
      // The header's own inverse polynomials.
      return [
        up + (sip.ap ? evalPoly(sip.ap, up, vp) : 0) + ctx.crpix1,
        vp + (sip.bp ? evalPoly(sip.bp, up, vp) : 0) + ctx.crpix2
      ];
    }
    // No inverse given: solve u + A(u, v) = u' by fixed-point iteration.
    let u = up;
    let v = vp;
    for (let k = 0; k < 50; k += 1) {
      const nu = up - (sip.a ? evalPoly(sip.a, u, v) : 0);
      const nv = vp - (sip.b ? evalPoly(sip.b, u, v) : 0);
      const done = Math.abs(nu - u) < 1e-9 && Math.abs(nv - v) < 1e-9;
      u = nu;
      v = nv;
      if (done) {
        break;
      }
    }
    return [u + ctx.crpix1, v + ctx.crpix2];
  }

  function formatPix2Wcs(ctx: WcsContext, lon: number, lat: number): string {
    const sys = ctx.system;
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

  /** A celestial WCS, for callers that want numbers rather than JS9's strings. */
  export interface Celestial {
    /** Projection code (TAN, ZPN, HPX…; TPV, TNX, ZPX for those distortions). */
    projection: string;
    /** SIP, TPV, TNX, ZPX, or null. */
    distortion: string | null;
    /** The header's frame and equinox; ICRS, FK5, FK4, galactic or ecliptic. */
    frame: Frame;
    equinox: number;
    /** Pixel (FITS, 1-based) -> (longitude, latitude) in the header's frame, degrees; null off the projection. */
    pixToWorld(x: number, y: number): [number, number] | null;
    /** (longitude, latitude) in the header's frame -> pixel; null where the projection cannot show it. */
    worldToPix(lon: number, lat: number): [number, number] | null;
    /** (longitude, latitude) from the header's frame to another (null: FK4, which is not converted). */
    convert(lon: number, lat: number, to: "ICRS" | "FK5" | "galactic" | "ecliptic"): [number, number] | null;
    /** The linear part: CD matrix [CD1_1, CD1_2, CD2_1, CD2_2] (degrees per pixel), reference pixel and value. */
    cd: [number, number, number, number];
    crpix: [number, number];
    crval: [number, number];
  }

  /**
   * The celestial WCS of a header (keyword -> value, as parsed from the
   * cards), or null when it has none fixi can read exactly.
   */
  export function celestial(header: Record<string, any>): Celestial | null {
    const ctx = header && typeof header === "object" ? buildContext(header) : null;
    if (!ctx || !ctx.celestial || !ctx.frame) {
      return null;
    }
    const own = { frame: ctx.frame, equinox: ctx.equinox };
    return {
      projection: ctx.ptype,
      distortion: ctx.distortion ? ctx.distortion.name : ctx.sip && (ctx.sip.a || ctx.sip.b) ? "SIP" : null,
      frame: ctx.frame,
      equinox: ctx.equinox,
      pixToWorld: (x, y) => pixToNative(ctx, x, y),
      worldToPix: (lon, lat) => nativeToPix(ctx, lon, lat),
      convert: (lon, lat, to) => ctx.frame === "FK4" ? null : convert(lon, lat, own, { frame: to, equinox: 2000 }),
      cd: [ctx.cd11, ctx.cd12, ctx.cd21, ctx.cd22],
      crpix: [ctx.crpix1, ctx.crpix2],
      crval: [ctx.crval1, ctx.crval2]
    };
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
      radecsys: ctx.radecsys,
      equinox: ctx.equinox
    });
  }

  /**
   * The output system; with `system`, switch to it when the coordinates can
   * be converted exactly (ICRS, FK5, galactic, ecliptic; FK4 only when the
   * header is FK4), else keep the current one.
   */
  export function wcssys(id: number, system?: string): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    if (system && String(system).trim()) {
      const next = toSystemName(system);
      if (next && convertible(ctx, next)) {
        ctx.system = next;
        if (next === "linear" || next === "galactic" || next === "ecliptic") {
          ctx.units = "degrees";
        }
      }
    }

    return ctx.system;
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

    // Off the projection (beyond an all-sky map's edge, the far side of a
    // TAN projection): an empty string, which callers split and trim like
    // any other (null stays for a bad handle or arguments).
    const native = pixToNative(ctx, x, y);
    if (!native) {
      return "";
    }
    const [lon, lat] = ctx.celestial
      ? convert(native[0], native[1], { frame: ctx.frame as Frame, equinox: ctx.equinox }, outputFrame(ctx))
      : native;

    return formatPix2Wcs(ctx, lon, lat);
  }

  /** World coordinates, degrees, in the output system -> "x y" pixel, or null. */
  export function wcs2pix(id: number, lon: number, lat: number): string | null {
    const ctx = getContext(id);
    if (!ctx) {
      return null;
    }

    const a = Number(lon);
    const d = Number(lat);
    if (!Number.isFinite(a) || !Number.isFinite(d)) {
      return null;
    }

    const [nlon, nlat] = ctx.celestial
      ? convert(a, d, outputFrame(ctx), { frame: ctx.frame as Frame, equinox: ctx.equinox })
      : [a, d];
    const pix = nativeToPix(ctx, nlon, nlat);
    if (!pix) {
      return "";
    }

    return pix[0].toFixed(6) + " " + pix[1].toFixed(6);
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
