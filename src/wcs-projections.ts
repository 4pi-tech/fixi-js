namespace FixiWcsProjections {
  // ---------------------------------------------------------------------
  // The spherical projections of FITS WCS paper II (Calabretta & Greisen
  // 2002) and HEALPix (Calabretta & Roukema 2007, Calabretta & Lowe 2013):
  // all those WCSLIB knows, with their PV parameters, plus the legacy NCP
  // and GLS. Native spherical (φ, θ) <-> projection plane (x, y), degrees,
  // with r0 = 180/π. A point a projection cannot show gives null.
  // ---------------------------------------------------------------------

  const D2R = Math.PI / 180;
  const R2D = 180 / Math.PI;
  const R0 = R2D;

  const sind = (a: number) => Math.sin(a * D2R);
  const cosd = (a: number) => Math.cos(a * D2R);
  const tand = (a: number) => Math.tan(a * D2R);
  const asind = (v: number) => Math.asin(Math.max(-1, Math.min(1, v))) * R2D;
  const atand = (v: number) => Math.atan(v) * R2D;
  const atan2d = (y: number, x: number) => Math.atan2(y, x) * R2D;

  /** φ in [-180, 180] (kept as given when already there, as WCSLIB does). */
  function wrap(phi: number): number {
    if (phi >= -180 && phi <= 180) {
      return phi;
    }
    return ((((phi + 180) % 360) + 360) % 360) - 180;
  }

  /** WCSLIB's choice between the two roots of the perspective projections. */
  function upperRoot(s: number, t: number): number {
    let a = s - t;
    let b = s + t + 180;
    if (a > 90) {
      a -= 360;
    }
    if (b > 90) {
      b -= 360;
    }
    return Math.max(a, b);
  }

  export interface Projection {
    code: string;
    /** Native coordinates of the reference point, degrees. */
    phi0: number;
    theta0: number;
    forward(phi: number, theta: number): [number, number] | null;
    inverse(x: number, y: number): [number, number] | null;
  }

  /** The projection's PV parameters: PVi_m on the latitude axis. */
  export type Params = (m: number) => number | undefined;

  interface Raw {
    theta0: number;
    forward(phi: number, theta: number): [number, number] | null;
    inverse(x: number, y: number): [number, number] | null;
    /** No round-trip check on the forward: the inverse is approximate (CSC), or the forward has its own limits. */
    approximate?: boolean;
  }

  /** Root of a monotonic f on [a, b] where f changes sign; null otherwise. */
  function bisect(f: (v: number) => number, a: number, b: number): number | null {
    let fa = f(a);
    const fb = f(b);
    if (fa === 0) {
      return a;
    }
    if (fb === 0) {
      return b;
    }
    if (!(fa * fb < 0)) {
      return null;
    }
    for (let k = 0; k < 200; k += 1) {
      const m = (a + b) / 2;
      const fm = f(m);
      if (fm === 0 || Math.abs(b - a) < 1e-15) {
        return m;
      }
      if (fa * fm < 0) {
        b = m;
      } else {
        a = m;
        fa = fm;
      }
    }
    return (a + b) / 2;
  }

  /** The larger root of a s² + 2 b s + c = 0 within [-1, 1] (a sine), or null. */
  function sineRoot(a: number, b: number, c: number): number | null {
    let roots: number[];
    if (Math.abs(a) < 1e-300) {
      roots = b === 0 ? [] : [-c / (2 * b)];
    } else {
      const d = b * b - a * c;
      if (d < 0) {
        if (d > -1e-12) {
          roots = [-b / a];
        } else {
          return null;
        }
      } else {
        const q = Math.sqrt(d);
        roots = [(-b + q) / a, (-b - q) / a];
      }
    }
    const ok = roots.filter((s) => s >= -1 - 1e-10 && s <= 1 + 1e-10).sort((p, q) => q - p);
    return ok.length ? Math.max(-1, Math.min(1, ok[0])) : null;
  }

  // --- zenithal (θ0 = 90°) ------------------------------------------------

  function zenithal(radius: (theta: number) => number | null, theta: (r: number) => number | null): Raw {
    return {
      theta0: 90,
      forward(phi, th) {
        const r = radius(th);
        return r === null ? null : [r * sind(phi), -r * cosd(phi)];
      },
      inverse(x, y) {
        const r = Math.hypot(x, y);
        const t = theta(r);
        return t === null ? null : [r === 0 ? 0 : atan2d(x, -y), t];
      }
    };
  }

  function azp(pv: Params): Raw | null {
    const mu = pv(1) ?? 0;
    const gamma = pv(2) ?? 0;
    if (mu === -1 || Math.abs(gamma) >= 90) {
      return null;
    }
    const tg = tand(gamma);
    const cg = cosd(gamma);
    const sg = sind(gamma);
    // Below θ = asin(−1/μ) the sphere overlaps itself (paper II, §5.1.1).
    const overlap = Math.abs(mu) > 1 ? asind(-1 / mu) : -90;
    const divergent = Math.abs(mu * cg) < 1;
    return {
      theta0: 90,
      approximate: true,
      forward(phi, theta) {
        const k = tg * cosd(phi);
        const s = mu + sind(theta) + cosd(theta) * k;
        if (s === 0 || theta < overlap) {
          return null;
        }
        if (divergent) {
          const t = mu / Math.sqrt(1 + k * k);
          if (Math.abs(t) <= 1 && theta < upperRoot(atand(-k), asind(t))) {
            return null;
          }
        }
        const r = R0 * (mu + 1) * cosd(theta) / s;
        return [r * sind(phi), -r * cosd(phi) / cg];
      },
      inverse(x, y) {
        const yc = y * cg;
        const r = Math.hypot(x, yc);
        if (r === 0) {
          return [0, 90];
        }
        const rho = r / (R0 * (mu + 1) + y * sg);
        const s = rho * mu / Math.sqrt(rho * rho + 1);
        if (Math.abs(s) > 1 + 1e-13) {
          return null;
        }
        return [atan2d(x, -yc), upperRoot(atan2d(1, rho), Math.abs(s) > 1 ? Math.sign(s) * 90 : asind(s))];
      }
    };
  }

  function szp(pv: Params): Raw | null {
    const mu = pv(1) ?? 0;
    const phic = pv(2) ?? 0;
    const thetac = pv(3) ?? 90;
    const xp = -mu * cosd(thetac) * sind(phic);
    const yp = mu * cosd(thetac) * cosd(phic);
    const zp = mu * sind(thetac) + 1;
    if (zp === 0) {
      return null;
    }
    const divergence = Math.abs(1 - zp) < 1 ? asind(1 - zp) : -90;
    return {
      theta0: 90,
      approximate: true,
      forward(phi, theta) {
        const t = 1 - sind(theta);
        const d = zp - t;
        if (d === 0 || theta < divergence) {
          return null;
        }
        if (Math.abs(mu) > 1) {
          // Overlap: hidden behind the sphere's limb seen from the point of projection.
          const k = xp * sind(phi) - yp * cosd(phi);
          const u = 1 / Math.sqrt((zp - 1) * zp - 1 + k * k);
          if (Math.abs(u) <= 1 && theta < upperRoot(atan2d(k, zp - 1), asind(u))) {
            return null;
          }
        }
        return [
          R0 * (zp * cosd(theta) * sind(phi) - xp * t) / d,
          -R0 * (zp * cosd(theta) * cosd(phi) + yp * t) / d
        ];
      },
      inverse(x, y) {
        const X = x / R0;
        const Y = y / R0;
        // zp cosθ sinφ = A(s), zp cosθ cosφ = B(s), s = sinθ.
        const a1 = X * (zp - 1) + xp;
        const a2 = X - xp;
        const b1 = -Y * (zp - 1) - yp;
        const b2 = -Y + yp;
        const s = sineRoot(a2 * a2 + b2 * b2 + zp * zp, a1 * a2 + b1 * b2, a1 * a1 + b1 * b1 - zp * zp);
        if (s === null) {
          return null;
        }
        const A = a1 + a2 * s;
        const B = b1 + b2 * s;
        const sign = zp < 0 ? -1 : 1;
        return [A === 0 && B === 0 ? 0 : atan2d(sign * A, sign * B), asind(s)];
      }
    };
  }

  /** SIN, generalised (slant orthographic, ξ = PV2_1, η = PV2_2); NCP is SIN with η = cot δ0. */
  function sin(xi: number, eta: number): Raw {
    const plain = xi === 0 && eta === 0;
    return {
      theta0: 90,
      approximate: true,
      forward(phi, theta) {
        if (plain ? theta < 0 : theta < -atand(xi * sind(phi) - eta * cosd(phi))) {
          return null;
        }
        const t = 1 - sind(theta);
        return [R0 * (cosd(theta) * sind(phi) + xi * t), -R0 * (cosd(theta) * cosd(phi) - eta * t)];
      },
      inverse(x, y) {
        const X = x / R0;
        const Y = y / R0;
        // cosθ sinφ = (X − ξ) + ξ s, cosθ cosφ = (η − Y) − η s.
        const a1 = X - xi;
        const b1 = eta - Y;
        const s = sineRoot(xi * xi + eta * eta + 1, xi * a1 - eta * b1, a1 * a1 + b1 * b1 - 1);
        if (s === null) {
          return null;
        }
        const A = a1 + xi * s;
        const B = b1 - eta * s;
        return [A === 0 && B === 0 ? 0 : atan2d(A, B), asind(s)];
      }
    };
  }

  function zpn(pv: Params): Raw | null {
    const p: number[] = [];
    for (let m = 0; m <= 20; m += 1) {
      p.push(pv(m) ?? 0);
    }
    let n = 20;
    while (n > 0 && p[n] === 0) {
      n -= 1;
    }
    if (n === 0) {
      return null;
    }
    const poly = (z: number) => {
      let s = 0;
      for (let m = n; m >= 0; m -= 1) {
        s = s * z + p[m];
      }
      return s;
    };
    const deriv = (z: number) => {
      let s = 0;
      for (let m = n; m >= 1; m -= 1) {
        s = s * z + m * p[m];
      }
      return s;
    };
    // The projection holds up to the first turning point of R(ζ) (or ζ = π).
    const rising = deriv(0) >= 0 ? 1 : -1;
    let zmax = Math.PI;
    const steps = 3600;
    for (let k = 1; k <= steps; k += 1) {
      const z = Math.PI * k / steps;
      if (rising * deriv(z) <= 0) {
        zmax = bisect((v) => deriv(v), Math.PI * (k - 1) / steps, z) ?? z;
        break;
      }
    }
    return {
      theta0: 90,
      forward(phi, theta) {
        const z = (90 - theta) * D2R;
        if (z > zmax + 1e-12) {
          return null;
        }
        const r = R0 * poly(z);
        return [r * sind(phi), -r * cosd(phi)];
      },
      inverse(x, y) {
        const r = Math.hypot(x, y) / R0;
        let z: number | null;
        if (n === 1) {
          z = (r - p[0]) / p[1];
        } else {
          z = bisect((v) => poly(v) - r, 0, zmax);
        }
        if (z === null || z < -1e-12 || z > zmax + 1e-12) {
          return null;
        }
        return [r === 0 ? 0 : atan2d(x, -y), 90 - z * R2D];
      }
    };
  }

  function air(pv: Params): Raw | null {
    const thetab = pv(1) ?? 90;
    if (thetab <= -90 || thetab > 90) {
      return null;
    }
    const xib = (90 - thetab) * D2R / 2;
    const cb = xib === 0 ? -0.5 : Math.log(Math.cos(xib)) / Math.tan(xib) ** 2;
    const radius = (xi: number) => xi === 0 ? 0 : -2 * R0 * (Math.log(Math.cos(xi)) / Math.tan(xi) + cb * Math.tan(xi));
    return zenithal(
      (theta) => theta <= -90 ? null : radius((90 - theta) * D2R / 2),
      (r) => {
        if (r === 0) {
          return 90;
        }
        let hi = Math.PI / 4;
        while (radius(hi) < r && hi < Math.PI / 2 - 1e-12) {
          hi = (hi + Math.PI / 2) / 2;
        }
        const xi = bisect((v) => radius(v) - r, 0, hi);
        return xi === null ? null : 90 - 2 * xi * R2D;
      }
    );
  }

  // --- cylindrical and pseudo-cylindrical (θ0 = 0°) -------------------------

  function cylindrical(forward: (phi: number, theta: number) => [number, number] | null, inverse: (x: number, y: number) => [number, number] | null): Raw {
    return {
      theta0: 0,
      forward: (phi, theta) => forward(wrap(phi), theta),
      inverse(x, y) {
        const out = inverse(x, y);
        if (!out || Math.abs(out[0]) > 180 + 1e-9 || Math.abs(out[1]) > 90 + 1e-9) {
          return null;
        }
        return out;
      }
    };
  }

  function cyp(pv: Params): Raw | null {
    const mu = pv(1) ?? 1;
    const lambda = pv(2) ?? 1;
    if (lambda === 0 || mu === -lambda) {
      return null;
    }
    return cylindrical(
      (phi, theta) => {
        const d = mu + cosd(theta);
        return d === 0 ? null : [lambda * phi, R0 * (mu + lambda) * sind(theta) / d];
      },
      (x, y) => {
        const eta = y / (R0 * (mu + lambda));
        const s = eta * mu / Math.sqrt(eta * eta + 1);
        return Math.abs(s) > 1 ? null : [x / lambda, atan2d(eta, 1) + asind(s)];
      }
    );
  }

  function cea(pv: Params): Raw | null {
    const lambda = pv(1) ?? 1;
    if (!(lambda > 0 && lambda <= 1)) {
      return null;
    }
    return cylindrical(
      (phi, theta) => [phi, R0 * sind(theta) / lambda],
      (x, y) => {
        const s = y * D2R * lambda;
        return Math.abs(s) > 1 + 1e-12 ? null : [x, asind(s)];
      }
    );
  }

  const car = () => cylindrical((phi, theta) => [phi, theta], (x, y) => [x, y]);

  const mer = () => cylindrical(
    (phi, theta) => Math.abs(theta) >= 90 ? null : [phi, R0 * Math.log(tand((90 + theta) / 2))],
    (x, y) => [x, 2 * atand(Math.exp(y * D2R)) - 90]
  );

  const sfl = () => cylindrical(
    (phi, theta) => [phi * cosd(theta), theta],
    (x, y) => {
      if (Math.abs(y) > 90) {
        return null;
      }
      const c = cosd(y);
      return [c === 0 ? 0 : x / c, y];
    }
  );

  const par = () => cylindrical(
    (phi, theta) => [phi * (2 * cosd(2 * theta / 3) - 1), 180 * sind(theta / 3)],
    (x, y) => {
      const s = y / 180;
      if (Math.abs(s) > 1) {
        return null;
      }
      const d = 1 - 4 * s * s;
      if (d === 0) {
        return Math.abs(x) < 1e-13 ? [0, 3 * asind(s)] : null;
      }
      return [x / d, 3 * asind(s)];
    }
  );

  const mol = () => cylindrical(
    (phi, theta) => {
      // γ: π sinθ = 2γ + sin 2γ.
      const target = Math.PI * sind(theta);
      let g = theta * D2R;
      if (Math.abs(theta) < 90) {
        for (let k = 0; k < 100; k += 1) {
          const f = 2 * g + Math.sin(2 * g) - target;
          const step = f / (2 + 2 * Math.cos(2 * g));
          g -= step;
          if (Math.abs(step) < 1e-15) {
            break;
          }
        }
      }
      return [2 * Math.SQRT2 / Math.PI * phi * Math.cos(g), Math.SQRT2 * R0 * Math.sin(g)];
    },
    (x, y) => {
      const s = y / (Math.SQRT2 * R0);
      if (Math.abs(s) > 1) {
        return null;
      }
      const g = Math.asin(s);
      const c = Math.cos(g);
      const phi = c === 0 ? 0 : Math.PI * x / (2 * Math.SQRT2 * c);
      return [phi, asind((2 * g + Math.sin(2 * g)) / Math.PI)];
    }
  );

  const ait = () => cylindrical(
    (phi, theta) => {
      const g = R0 * Math.sqrt(2 / (1 + cosd(theta) * cosd(phi / 2)));
      return [2 * g * cosd(theta) * sind(phi / 2), g * sind(theta)];
    },
    (x, y) => {
      let zz = 1 - (x * D2R / 4) ** 2 - (y * D2R / 2) ** 2;
      if (zz < 0.5) {
        if (zz < 0.5 - 1e-13) {
          return null;
        }
        zz = 0.5;
      }
      const z = Math.sqrt(zz);
      const s = y * D2R * z;
      return Math.abs(s) > 1 + 1e-13 ? null : [2 * atan2d(z * x * D2R / 2, 2 * zz - 1), asind(s)];
    }
  );

  // --- conic (θ0 = θa) -------------------------------------------------------

  function conic(thetaA: number, c: number, y0: number, radius: (theta: number) => number | null, theta: (r: number) => number | null): Raw | null {
    if (c === 0 || !Number.isFinite(c) || !Number.isFinite(y0)) {
      return null;
    }
    return {
      theta0: thetaA,
      forward(phi, th) {
        const r = radius(th);
        if (r === null || !Number.isFinite(r)) {
          return null;
        }
        const a = c * wrap(phi);
        return [r * sind(a), -r * cosd(a) + y0];
      },
      inverse(x, y) {
        const dy = y0 - y;
        let r = Math.hypot(x, dy);
        if (thetaA < 0) {
          r = -r;
        }
        const a = r === 0 ? 0 : atan2d(x / r, dy / r);
        const phi = a / c;
        if (Math.abs(phi) > 180 + 1e-9) {
          return null;
        }
        const t = theta(r);
        return t === null || Math.abs(t) > 90 + 1e-9 ? null : [phi, t];
      }
    };
  }

  function cop(pv: Params): Raw | null {
    const ta = pv(1);
    const eta = pv(2) ?? 0;
    if (ta === undefined || ta === 0 || Math.abs(ta) >= 90) {
      return null;
    }
    const k = R0 * cosd(eta);
    const cot = 1 / tand(ta);
    return conic(ta, sind(ta), k * cot,
      (theta) => Math.abs(theta - ta) >= 90 ? null : k * (cot - tand(theta - ta)),
      (r) => ta + atand(cot - r / k));
  }

  function coe(pv: Params): Raw | null {
    const ta = pv(1);
    const eta = pv(2) ?? 0;
    if (ta === undefined) {
      return null;
    }
    const s1 = sind(ta - eta);
    const s2 = sind(ta + eta);
    const gamma = s1 + s2;
    if (gamma === 0) {
      return null;
    }
    const c = gamma / 2;
    const radius = (theta: number) => {
      const q = 1 + s1 * s2 - gamma * sind(theta);
      return q < 0 ? null : (R0 / c) * Math.sqrt(q);
    };
    const y0 = radius(ta);
    if (y0 === null) {
      return null;
    }
    return conic(ta, c, y0, radius, (r) => {
      const s = (1 + s1 * s2 - (r * c / R0) ** 2) / gamma;
      return Math.abs(s) > 1 + 1e-12 ? null : asind(s);
    });
  }

  function cod(pv: Params): Raw | null {
    const ta = pv(1);
    const eta = pv(2) ?? 0;
    if (ta === undefined || ta === 0) {
      return null;
    }
    const c = eta === 0 ? sind(ta) : sind(ta) * sind(eta) / (eta * D2R);
    const yb = eta === 0 ? R0 / tand(ta) : eta / tand(eta) / tand(ta);
    return conic(ta, c, yb, (theta) => ta - theta + yb, (r) => ta + yb - r);
  }

  function coo(pv: Params): Raw | null {
    const ta = pv(1);
    const eta = pv(2) ?? 0;
    if (ta === undefined) {
      return null;
    }
    const t1 = ta - eta;
    const t2 = ta + eta;
    const tan1 = tand((90 - t1) / 2);
    const tan2 = tand((90 - t2) / 2);
    const c = t1 === t2 ? sind(t1) : Math.log(cosd(t2) / cosd(t1)) / Math.log(tan2 / tan1);
    if (c === 0 || !Number.isFinite(c)) {
      return null;
    }
    const psi = R0 * cosd(t1) / (c * tan1 ** c);
    const radius = (theta: number) => {
      if ((theta === -90 && c > 0) || (theta === 90 && c < 0)) {
        return null;
      }
      return psi * tand((90 - theta) / 2) ** c;
    };
    const y0 = radius(ta);
    if (y0 === null) {
      return null;
    }
    return conic(ta, c, y0, radius, (r) => {
      if (r === 0) {
        return c > 0 ? 90 : -90;
      }
      const q = r / psi;
      return q < 0 ? null : 90 - 2 * atand(q ** (1 / c));
    });
  }

  // --- polyconic and pseudoconic (θ0 = 0°) ----------------------------------

  function bon(pv: Params): Raw | null {
    const t1 = pv(1);
    if (t1 === undefined || Math.abs(t1) > 90) {
      return null;
    }
    if (t1 === 0) {
      return sfl();
    }
    const y0 = R0 / tand(t1) + t1;
    const sign = t1 < 0 ? -1 : 1;
    return {
      theta0: 0,
      forward(phi, theta) {
        const r = y0 - theta;
        if (r === 0) {
          return [0, y0];
        }
        const a = wrap(phi) * cosd(theta) / r;
        return [r * Math.sin(a), -r * Math.cos(a) + y0];
      },
      inverse(x, y) {
        const dy = y0 - y;
        const r = sign * Math.hypot(x, dy);
        const theta = y0 - r;
        if (Math.abs(theta) > 90 + 1e-9) {
          return null;
        }
        const a = r === 0 ? 0 : Math.atan2(x / r, dy / r);
        const c = cosd(theta);
        const phi = c === 0 ? 0 : a * r / c;
        return Math.abs(phi) > 180 + 1e-9 ? null : [phi, theta];
      }
    };
  }

  const pco = (): Raw => ({
    theta0: 0,
    forward(phi, theta) {
      const p = wrap(phi);
      if (theta === 0) {
        return [p, 0];
      }
      const e = p * sind(theta);
      const k = R0 / tand(theta);
      return [k * sind(e), theta + k * (1 - cosd(e))];
    },
    inverse(x, y) {
      if (Math.abs(y) < 1e-12) {
        return Math.abs(x) > 180 + 1e-9 ? null : [x, 0];
      }
      if (Math.abs(Math.abs(y) - 90) < 1e-12) {
        return [0, Math.sign(y) * 90];
      }
      // x² + (y − θ)² − 2 (y − θ) r0 cot θ = 0, θ between 0 and y.
      const f = (t: number) => x * x + (y - t) ** 2 - 2 * (y - t) * R0 / tand(t);
      const theta = Math.abs(y) < 1e-4
        ? y / (1 + x * x * D2R / (2 * R0))
        : bisect(f, Math.sign(y) * 1e-300, y);
      if (theta === null || Math.abs(theta) > 90 + 1e-9) {
        return null;
      }
      const k = R0 / tand(theta);
      const e = atan2d(x / k, (k - (y - theta)) / k);
      const phi = e / sind(theta);
      return Math.abs(phi) > 180 + 1e-9 ? null : [phi, theta];
    }
  });

  // --- quadrilateralized spherical cubes (θ0 = 0°) ---------------------------

  type Face = { xi: number; eta: number; zeta: number; x0: number; y0: number };

  function faceOf(phi: number, theta: number): Face {
    const l = cosd(theta) * cosd(phi);
    const m = cosd(theta) * sind(phi);
    const n = sind(theta);
    let face = 0;
    let best = n;
    const all = [n, l, m, -l, -m, -n];
    for (let k = 1; k < 6; k += 1) {
      if (all[k] > best) {
        best = all[k];
        face = k;
      }
    }
    switch (face) {
      case 0: return { xi: m, eta: -l, zeta: n, x0: 0, y0: 2 };
      case 1: return { xi: m, eta: n, zeta: l, x0: 0, y0: 0 };
      case 2: return { xi: -l, eta: n, zeta: m, x0: 2, y0: 0 };
      case 3: return { xi: -m, eta: n, zeta: -l, x0: 4, y0: 0 };
      case 4: return { xi: l, eta: n, zeta: -m, x0: 6, y0: 0 };
      default: return { xi: m, eta: l, zeta: -n, x0: 0, y0: -2 };
    }
  }

  /** (x, y) in units of 45° -> the face and the position on it, in [-1, 1]. */
  function facePos(xf: number, yf: number): { face: number; chi: number; psi: number } | null {
    if (Math.abs(xf) <= 1) {
      if (Math.abs(yf) > 3) {
        return null;
      }
    } else if (Math.abs(xf) > 7 || Math.abs(yf) > 1) {
      return null;
    }
    // The faces repeat: those left of face 1 are faces 3 and 4.
    if (xf < -1) {
      xf += 8;
    }
    if (Math.abs(yf) > 1) {
      return yf > 0 ? { face: 0, chi: xf, psi: yf - 2 } : { face: 5, chi: xf, psi: yf + 2 };
    }
    if (xf > 5) {
      return { face: 4, chi: xf - 6, psi: yf };
    }
    if (xf > 3) {
      return { face: 3, chi: xf - 4, psi: yf };
    }
    if (xf > 1) {
      return { face: 2, chi: xf - 2, psi: yf };
    }
    return { face: 1, chi: xf, psi: yf };
  }

  function sphereOf(face: number, xi: number, eta: number, zeta: number): [number, number] {
    let l: number;
    let m: number;
    let n: number;
    switch (face) {
      case 0: m = xi; l = -eta; n = zeta; break;
      case 1: m = xi; n = eta; l = zeta; break;
      case 2: l = -xi; n = eta; m = zeta; break;
      case 3: m = -xi; n = eta; l = -zeta; break;
      case 4: l = xi; n = eta; m = -zeta; break;
      default: m = xi; l = eta; n = -zeta;
    }
    return [l === 0 && m === 0 ? 0 : atan2d(m, l), asind(n)];
  }

  function quadcube(toFace: (xi: number, eta: number, zeta: number) => [number, number], fromFace: (chi: number, psi: number) => [number, number, number] | null, approximate = false): Raw {
    return {
      theta0: 0,
      approximate,
      forward(phi, theta) {
        const f = faceOf(phi, theta);
        const [chi, psi] = toFace(f.xi, f.eta, f.zeta);
        return [45 * (f.x0 + chi), 45 * (f.y0 + psi)];
      },
      inverse(x, y) {
        const p = facePos(x / 45, y / 45);
        if (!p) {
          return null;
        }
        const v = fromFace(p.chi, p.psi);
        return v ? sphereOf(p.face, v[0], v[1], v[2]) : null;
      }
    };
  }

  const tsc = () => quadcube(
    (xi, eta, zeta) => [xi / zeta, eta / zeta],
    (chi, psi) => {
      const zeta = 1 / Math.sqrt(1 + chi * chi + psi * psi);
      return [chi * zeta, psi * zeta, zeta];
    }
  );

  // COBE quadrilateralized spherical cube (Chan & O'Neill 1975): the forward
  // and inverse are polynomial fits, as in WCSLIB, and not exact inverses.
  const CSC = {
    gstar: 1.37484847732, mm: 0.004869491981, gamma: -0.13161671474, omega1: -0.159596235474,
    d0: 0.0759196200467, d1: -0.0217762490699,
    c00: 0.141189631152, c10: 0.0809701286525, c01: -0.281528535557, c11: 0.15384112876, c20: -0.178251207466, c02: 0.106959469314
  };
  const CSC_P = [
    [-0.27292696, -0.02819452, 0.27058160, -0.60441560, 0.93412077, -0.63915306, 0.14381585],
    [-0.07629969, -0.01471565, -0.56800938, 1.50880086, -1.41601920, 0.52032238],
    [-0.22797056, 0.48051509, 0.30803317, -0.93678576, 0.33887446],
    [0.54852384, -1.74114454, 0.98938102, 0.08693841],
    [-0.62930065, 1.71547508, -0.83180469],
    [0.25795794, -0.53022337],
    [0.02584375]
  ];

  function cscForward(a: number, b: number): number {
    const c = CSC;
    const a2 = a * a;
    const b2 = b * b;
    const sumC = c.c00 + c.c10 * a2 + c.c01 * b2 + c.c11 * a2 * b2 + c.c20 * a2 * a2 + c.c02 * b2 * b2;
    return a * c.gstar + a * a2 * (1 - c.gstar) +
      a * b2 * (1 - a2) * (c.gamma + (c.mm - c.gamma) * a2 + (1 - b2) * sumC) +
      a * a2 * (1 - a2) * (c.omega1 - (1 - a2) * (c.d0 + c.d1 * a2));
  }

  function cscInverse(x: number, y: number): number {
    const x2 = x * x;
    const y2 = y * y;
    let sum = 0;
    let xp = 1;
    for (let i = 0; i < CSC_P.length; i += 1) {
      let yp = 1;
      for (let j = 0; j < CSC_P[i].length; j += 1) {
        sum += CSC_P[i][j] * xp * yp;
        yp *= y2;
      }
      xp *= x2;
    }
    return x + x * (1 - x2) * sum;
  }

  const csc = () => quadcube(
    (xi, eta, zeta) => {
      const a = xi / zeta;
      const b = eta / zeta;
      return [cscForward(a, b), cscForward(b, a)];
    },
    (chi, psi) => {
      const a = cscInverse(chi, psi);
      const b = cscInverse(psi, chi);
      const zeta = 1 / Math.sqrt(1 + a * a + b * b);
      return [a * zeta, b * zeta, zeta];
    },
    true
  );

  const qsc = () => quadcube(
    (xi, eta, zeta) => {
      if (xi === 0 && eta === 0) {
        return [0, 0];
      }
      // 1 − ζ, accurately near the face's centre.
      const omz = (xi * xi + eta * eta) / (1 + zeta);
      const side = (u: number, v: number): [number, number] => {
        const w = v / u;
        const t = Math.sign(u) * Math.sqrt(omz / (1 - 1 / Math.sqrt(2 + w * w)));
        return [t, (t / 15) * (atand(w) - asind(w / Math.sqrt(2 * (1 + w * w))))];
      };
      if (Math.abs(xi) >= Math.abs(eta)) {
        return side(xi, eta);
      }
      const [p, c] = side(eta, xi);
      return [c, p];
    },
    (chi, psi) => {
      if (chi === 0 && psi === 0) {
        return [0, 0, 1];
      }
      const side = (t: number, s: number): [number, number, number] | null => {
        const w = 15 * s / t;
        const beta = atan2d(sind(w), Math.SQRT2 - cosd(w));
        const omega = tand(w + beta);
        const zeta = 1 - t * t * (1 - 1 / Math.sqrt(2 + omega * omega));
        if (zeta < -1 - 1e-12 || zeta > 1) {
          return null;
        }
        const u = Math.sign(t) * Math.sqrt(Math.max(0, 1 - zeta * zeta) / (1 + omega * omega));
        return [u, omega * u, zeta];
      };
      if (Math.abs(chi) >= Math.abs(psi)) {
        return side(chi, psi);
      }
      const v = side(psi, chi);
      return v ? [v[1], v[0], v[2]] : null;
    }
  );

  // --- HEALPix (θ0 = 0°) and its polar "butterfly" XPH (θ0 = 90°) -----------

  function hpx(pv: Params): Raw | null {
    const H = Math.round(pv(1) ?? 4);
    const K = Math.round(pv(2) ?? 3);
    if (H < 1 || K < 1) {
      return null;
    }
    const half = 180 / H;
    const sx = (K - 1) / K;
    const eq = 90 * K / H;
    const ylim = half * (K + 1) / 2;
    // Offset from the centre of the facet (centres at odd multiples of 180/H
    // from −180); with K even, the southern polar facets are shifted half a
    // facet (Calabretta & Roukema 2007).
    const offsetFrom = (v: number, shifted: boolean) => {
      let d = v - (-180 + (2 * Math.floor((v + 180) * H / 360) + 1) * half);
      if (shifted) {
        d += (Math.floor(v / half) + (H % 2)) % 2 !== 0 ? -half : half;
      }
      return d;
    };
    return {
      theta0: 0,
      // WCSLIB puts no limits on the forward: a point on a facet's edge stays.
      approximate: true,
      forward(phi, theta) {
        const p = wrap(phi);
        const s = sind(theta);
        if (Math.abs(s) <= sx) {
          return [p, eq * s];
        }
        const sigma = Math.sqrt(K * (1 - Math.abs(s)));
        const d = offsetFrom(p, K % 2 === 0 && theta <= 0);
        let x = p + d * (sigma - 1);
        if (x > 180) {
          x = 360 - x;
        }
        return [x, (theta < 0 ? -1 : 1) * half * ((K + 1) / 2 - sigma)];
      },
      inverse(x, y) {
        const ay = Math.abs(y);
        if (ay <= half * (K - 1) / 2) {
          return Math.abs(x) > 180 + 1e-12 ? null : [x, asind(y / eq)];
        }
        if (ay > ylim) {
          return null;
        }
        const sigma = (K + 1) / 2 - ay / half;
        const d = offsetFrom(x, K % 2 === 0 && y <= 0);
        let phi = x;
        let theta = 90;
        if (sigma === 0) {
          if (Math.abs(d) > 1e-12) {
            return null;
          }
        } else {
          const t = 1 - sigma * sigma / K;
          if (t < -1) {
            return null;
          }
          const r = d / sigma;
          if (Math.abs(r) >= half + 1e-12) {
            return null;
          }
          phi = x + r - d;
          theta = asind(t);
        }
        if (Math.abs(phi) > 180 + 1e-12) {
          return null;
        }
        return [Math.max(-180, Math.min(180, phi)), y < 0 ? -theta : theta];
      }
    };
  }

  const xph = (): Raw => {
    const w = Math.SQRT1_2;
    return {
      theta0: 90,
      approximate: true,
      forward(phi, theta) {
        const chi = ((phi + 180) % 360 + 360) % 360;
        const quadrant = Math.min(3, Math.floor(chi / 90));
        const psi = chi - 90 * quadrant;
        const s = sind(theta);
        let xi: number;
        let eta: number;
        if (Math.abs(s) <= 2 / 3) {
          xi = psi;
          eta = 67.5 * s;
        } else {
          const sigma = Math.sqrt(3 * (1 - Math.abs(s)));
          xi = 45 + (psi - 45) * sigma;
          eta = (theta > 0 ? 1 : -1) * (90 - 45 * sigma);
        }
        xi -= 45;
        eta -= 90;
        let x: number;
        let y: number;
        switch (quadrant) {
          case 0: x = xi + eta; y = eta - xi; break;
          case 1: x = xi - eta; y = xi + eta; break;
          case 2: x = -xi - eta; y = xi - eta; break;
          default: x = eta - xi; y = -xi - eta;
        }
        return [w * y, -w * x];
      },
      inverse(x, y) {
        const X = -y / w;
        const Y = x / w;
        // Back into a quadrant's frame: the quadrant whose (ξ, η) fit.
        for (let quadrant = 0; quadrant < 4; quadrant += 1) {
          let xi: number;
          let eta: number;
          switch (quadrant) {
            case 0: xi = (X - Y) / 2; eta = (X + Y) / 2; break;
            case 1: xi = (X + Y) / 2; eta = (Y - X) / 2; break;
            case 2: xi = (Y - X) / 2; eta = -(X + Y) / 2; break;
            default: xi = -(X + Y) / 2; eta = (X - Y) / 2;
          }
          xi += 45;
          eta += 90;
          if (xi < -1e-9 || xi > 90 + 1e-9) {
            continue;
          }
          let psi: number;
          let theta: number;
          if (Math.abs(eta) <= 45) {
            psi = xi;
            theta = asind(eta / 67.5);
          } else {
            const sigma = (90 - Math.abs(eta)) / 45;
            if (sigma < -1e-12 || sigma > 1 || Math.abs(xi - 45) > 45 * sigma + 1e-9) {
              continue;
            }
            if (sigma <= 1e-12) {
              return [0, eta > 0 ? 90 : -90];
            }
            psi = 45 + (xi - 45) / sigma;
            if (psi < -1e-9 || psi > 90 + 1e-9) {
              continue;
            }
            theta = (eta > 0 ? 1 : -1) * asind(1 - sigma * sigma / 3);
          }
          return [wrap(psi + 90 * quadrant - 180), theta];
        }
        return null;
      }
    };
  };

  // --- the set ---------------------------------------------------------------

  /** Every projection code this module knows. */
  export const CODES = [
    "AZP", "SZP", "TAN", "STG", "SIN", "NCP", "ARC", "ZPN", "ZEA", "AIR",
    "CYP", "CEA", "CAR", "MER", "SFL", "GLS", "PAR", "MOL", "AIT",
    "COP", "COE", "COD", "COO", "BON", "PCO", "TSC", "CSC", "QSC", "HPX", "XPH"
  ];

  function raw(code: string, pv: Params, lat0: number): Raw | null {
    switch (code) {
      case "AZP": return azp(pv);
      case "SZP": return szp(pv);
      case "TAN": return zenithal((t) => t <= 0 ? null : R0 / tand(t), (r) => atan2d(R0, r));
      case "STG": return zenithal((t) => t <= -90 ? null : 2 * R0 * tand((90 - t) / 2), (r) => 90 - 2 * atand(r * D2R / 2));
      case "SIN": return sin(pv(1) ?? 0, pv(2) ?? 0);
      case "NCP": {
        // Legacy north-celestial-pole: SIN with η = cot δ0.
        const t = tand(lat0);
        return t === 0 ? null : sin(0, 1 / t);
      }
      case "ARC": return zenithal((t) => 90 - t, (r) => r > 180 ? null : 90 - r);
      case "ZPN": return zpn(pv);
      case "ZEA": return zenithal((t) => 2 * R0 * sind((90 - t) / 2), (r) => {
        const s = r * D2R / 2;
        return s > 1 + 1e-12 ? null : 90 - 2 * asind(s);
      });
      case "AIR": return air(pv);
      case "CYP": return cyp(pv);
      case "CEA": return cea(pv);
      case "CAR": return car();
      case "MER": return mer();
      case "SFL":
      case "GLS": return sfl();
      case "PAR": return par();
      case "MOL": return mol();
      case "AIT": return ait();
      case "COP": return cop(pv);
      case "COE": return coe(pv);
      case "COD": return cod(pv);
      case "COO": return coo(pv);
      case "BON": return bon(pv);
      case "PCO": return pco();
      case "TSC": return tsc();
      case "CSC": return csc();
      case "QSC": return qsc();
      case "HPX": return hpx(pv);
      case "XPH": return xph();
    }
    return null;
  }

  /** Angular distance between two directions, degrees (small-angle accurate). */
  function separation(p1: number, t1: number, p2: number, t2: number): number {
    const a = [cosd(t1) * cosd(p1), cosd(t1) * sind(p1), sind(t1)];
    const b = [cosd(t2) * cosd(p2), cosd(t2) * sind(p2), sind(t2)];
    return 2 * asind(Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]) / 2);
  }

  /**
   * A projection by its code, with its PV parameters (`pv(m)`: PVi_m of the
   * latitude axis) and the native coordinates of the reference point, φ0 /
   * θ0, when the header moves it (PVj_1, PVj_2 of the longitude axis). `lat0`: the reference
   * latitude, which NCP needs. Null for an unknown code or bad parameters.
   */
  export function create(code: string, pv: Params, lat0: number, phi0?: number, theta0?: number): Projection | null {
    const p = raw(code, pv, lat0);
    if (!p) {
      return null;
    }
    // A reference point other than the projection's own moves the native
    // pole only: like WCSLIB (celprm.offset false), the plane is not shifted.
    const ph0 = phi0 ?? 0;
    const th0 = theta0 ?? p.theta0;
    return {
      code,
      phi0: ph0,
      theta0: th0,
      forward(phi, theta) {
        const xy = p.forward(phi, theta);
        if (!xy || !Number.isFinite(xy[0]) || !Number.isFinite(xy[1])) {
          return null;
        }
        // On the projection only if the plane leads back to the same point
        // (the far side of AZP, SZP, slant SIN, conics, ZPN beyond its turn…).
        if (!p.approximate) {
          const back = p.inverse(xy[0], xy[1]);
          if (!back || separation(phi, theta, back[0], back[1]) > 1e-7) {
            return null;
          }
        }
        return xy;
      },
      inverse(x, y) {
        const out = p.inverse(x, y);
        return out && Number.isFinite(out[0]) && Number.isFinite(out[1]) ? out : null;
      }
    };
  }
}
