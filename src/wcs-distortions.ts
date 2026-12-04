namespace FixiWcsDistortions {
  // ---------------------------------------------------------------------
  // Distortions applied to intermediate world coordinates (degrees, after
  // the CD matrix, before the projection):
  // - TPV (SCAMP, DECam, …): a polynomial in ξ, η and r of degree up to 7,
  //   PV1_0…39 for the first axis, PV2_0…39 for the second (FITS WCS
  //   distortion paper draft, as WCSLIB and SWarp read it);
  // - TNX and ZPX (IRAF): Chebyshev, Legendre or power-series surfaces read
  //   from the WATn_ cards (lngcor, latcor), added to ξ and η.
  // The inverse is found by Newton iterations.
  // ---------------------------------------------------------------------

  type Header = Record<string, any>;

  export interface Distortion {
    name: string;
    /** Distorted (as measured) -> corrected intermediate coordinates. */
    apply(x: number, y: number): [number, number];
    /** Corrected -> distorted; null when the iterations do not converge. */
    invert(x: number, y: number): [number, number] | null;
  }

  function num(h: Header, key: string): number | undefined {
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

  /** Solves apply(x, y) = (tx, ty), from (tx, ty). */
  function newton(apply: (x: number, y: number) => [number, number], tx: number, ty: number): [number, number] | null {
    let x = tx;
    let y = ty;
    for (let k = 0; k < 60; k += 1) {
      const [fx, fy] = apply(x, y);
      const ex = fx - tx;
      const ey = fy - ty;
      if (Math.abs(ex) < 1e-13 && Math.abs(ey) < 1e-13) {
        return [x, y];
      }
      const h = 1e-7 * Math.max(1e-3, Math.abs(x), Math.abs(y));
      const [ax, ay] = apply(x + h, y);
      const [bx, by] = apply(x, y + h);
      const j11 = (ax - fx) / h;
      const j21 = (ay - fy) / h;
      const j12 = (bx - fx) / h;
      const j22 = (by - fy) / h;
      const det = j11 * j22 - j12 * j21;
      if (!Number.isFinite(det) || det === 0) {
        return null;
      }
      const dx = (j22 * ex - j12 * ey) / det;
      const dy = (-j21 * ex + j11 * ey) / det;
      x -= dx;
      y -= dy;
      if (!Number.isFinite(x) || !Number.isFinite(y)) {
        return null;
      }
      if (Math.abs(dx) < 1e-14 && Math.abs(dy) < 1e-14) {
        return [x, y];
      }
    }
    const [fx, fy] = apply(x, y);
    return Math.abs(fx - tx) < 1e-10 && Math.abs(fy - ty) < 1e-10 ? [x, y] : null;
  }

  // --- TPV -----------------------------------------------------------------

  /** TPV terms 0…39: powers of (u, v) and odd powers of r = √(u² + v²). */
  const TPV_TERMS: Array<[number, number] | number> = (() => {
    const terms: Array<[number, number] | number> = [];
    for (let n = 0; n <= 7; n += 1) {
      for (let j = 0; j <= n; j += 1) {
        terms.push([n - j, j]);
      }
      if (n % 2 === 1) {
        // r, r³, r⁵, r⁷ follow the terms of degree 1, 3, 5, 7.
        terms.push(n);
      }
    }
    return terms;
  })();

  function tpvPoly(c: number[], u: number, v: number): number {
    const r = Math.hypot(u, v);
    let sum = 0;
    for (let k = 0; k < c.length; k += 1) {
      if (c[k] === 0) {
        continue;
      }
      const t = TPV_TERMS[k];
      sum += c[k] * (typeof t === "number" ? r ** t : u ** t[0] * v ** t[1]);
    }
    return sum;
  }

  /** TPV from PV1_m and PV2_m; null when none is given (plain TAN). */
  export function tpv(h: Header): Distortion | null {
    const a: number[] = [];
    const b: number[] = [];
    let any = false;
    for (let m = 0; m < 40; m += 1) {
      const p = num(h, "PV1_" + m);
      const q = num(h, "PV2_" + m);
      any = any || p !== undefined || q !== undefined;
      a.push(p ?? (m === 1 ? 1 : 0));
      b.push(q ?? (m === 1 ? 1 : 0));
    }
    if (!any) {
      return null;
    }
    // The second axis takes its arguments swapped: PV2_1 multiplies η.
    const apply = (x: number, y: number): [number, number] => [tpvPoly(a, x, y), tpvPoly(b, y, x)];
    return { name: "TPV", apply, invert: (x, y) => newton(apply, x, y) };
  }

  // --- IRAF surfaces (TNX, ZPX) --------------------------------------------

  /** The WATn_ cards of an axis, joined: IRAF splits the text in 68-character pieces. */
  export function watText(h: Header, axis: number): string {
    let text = "";
    for (let k = 1; k < 1000; k += 1) {
      const v = h["WAT" + axis + "_" + String(k).padStart(3, "0")];
      if (v === undefined) {
        break;
      }
      // Trailing spaces of a card were trimmed when the header was read: back to 68.
      text += String(v).padEnd(68, " ");
    }
    return text;
  }

  interface Surface {
    type: number;
    xorder: number;
    yorder: number;
    xterms: number;
    xmin: number;
    xmax: number;
    ymin: number;
    ymax: number;
    coeff: number[];
  }

  function parseSurface(text: string, key: string): Surface | null | "bad" {
    const m = text.match(new RegExp(key + "\\s*=\\s*\"([^\"]*)\""));
    if (!m) {
      return null;
    }
    const v = m[1].trim().split(/\s+/).map(Number);
    if (v.length < 8 || v.some((x) => !Number.isFinite(x))) {
      return "bad";
    }
    const [type, xorder, yorder, xterms, xmin, xmax, ymin, ymax] = v;
    const coeff = v.slice(8);
    const order = Math.min(xorder, yorder);
    const count = xterms === 0 ? xorder + yorder - 1 : xterms === 1 ? xorder * yorder : xorder * yorder - order * (order - 1) / 2;
    if (![1, 2, 3].includes(type) || ![0, 1, 2].includes(xterms) || xorder < 1 || yorder < 1 || coeff.length < count ||
        ((type === 1 || type === 2) && (xmax === xmin || ymax === ymin))) {
      return "bad";
    }
    return { type, xorder, yorder, xterms, xmin, xmax, ymin, ymax, coeff };
  }

  /** Basis functions 0…n-1 at v: power series, Chebyshev or Legendre. */
  function basis(type: number, n: number, v: number): number[] {
    const out = [1];
    if (n > 1) {
      out.push(v);
    }
    for (let k = 2; k < n; k += 1) {
      if (type === 3) {
        out.push(out[k - 1] * v);
      } else if (type === 1) {
        out.push(2 * v * out[k - 1] - out[k - 2]);
      } else {
        out.push(((2 * k - 1) * v * out[k - 1] - (k - 1) * out[k - 2]) / k);
      }
    }
    return out;
  }

  /** The surface at (x, y), as IRAF's gseval: rows of x terms for each power of y. */
  function evalSurface(s: Surface, x: number, y: number): number {
    let xn = x;
    let yn = y;
    if (s.type !== 3) {
      xn = (2 * x - (s.xmax + s.xmin)) / (s.xmax - s.xmin);
      yn = (2 * y - (s.ymax + s.ymin)) / (s.ymax - s.ymin);
    }
    const xb = basis(s.type, s.xorder, xn);
    const yb = basis(s.type, s.yorder, yn);
    const max = Math.max(s.xorder, s.yorder);
    let sum = 0;
    let c = 0;
    for (let j = 0; j < s.yorder; j += 1) {
      for (let i = 0; i < s.xorder; i += 1) {
        // No cross terms: x terms on the first row only; half: i + j < max.
        if ((s.xterms === 0 && j > 0 && i > 0) || (s.xterms === 2 && i + j > max - 1)) {
          continue;
        }
        sum += s.coeff[c] * xb[i] * yb[j];
        c += 1;
      }
    }
    return sum;
  }

  /**
   * TNX or ZPX corrections (lngcor on the first axis, latcor on the second);
   * null when there are none, "bad" when they cannot be read.
   */
  export function iraf(h: Header, name: string): Distortion | null | "bad" {
    const lng = parseSurface(watText(h, 1), "lngcor");
    const lat = parseSurface(watText(h, 2), "latcor");
    if (lng === "bad" || lat === "bad") {
      return "bad";
    }
    if (!lng && !lat) {
      return null;
    }
    const apply = (x: number, y: number): [number, number] => [
      x + (lng ? evalSurface(lng, x, y) : 0),
      y + (lat ? evalSurface(lat, x, y) : 0)
    ];
    return { name, apply, invert: (x, y) => newton(apply, x, y) };
  }

  /** ZPX: the ZPN coefficients IRAF writes in the WAT cards (projp0 = …). */
  export function watProjp(h: Header): Record<number, number> {
    const out: Record<number, number> = {};
    const text = watText(h, 1) + " " + watText(h, 2);
    const re = /projp(\d+)\s*=\s*([-+0-9.eEdD]+)/g;
    let m: RegExpExecArray | null;
    while ((m = re.exec(text))) {
      const v = Number(m[2].replace(/[dD]/, "E"));
      if (Number.isFinite(v)) {
        out[Number(m[1])] = v;
      }
    }
    return out;
  }
}
