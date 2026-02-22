namespace FixiRustAdapterZscale {
  function sampleZscaleValues(
    data: ArrayLike<number>,
    width: number,
    height: number,
    maxSamples: number,
    perLine: number
  ): number[] {
    const total = Math.max(0, Math.trunc(data.length || 0));
    if (total <= 0) {
      return [];
    }

    let w = FixiRustAdapterShared.clampInteger(width, 1, total);
    let h = FixiRustAdapterShared.clampInteger(height, 1, total);
    if (w * h > total) {
      w = total;
      h = 1;
    }

    const samplesGoal = FixiRustAdapterShared.clampInteger(maxSamples, 8, 1000000);
    const samplesPerLine = FixiRustAdapterShared.clampInteger(perLine, 1, w);
    const rowBudget = Math.max(1, Math.ceil(samplesGoal / samplesPerLine));
    const rowStep = Math.max(1, Math.floor(h / rowBudget));
    const colStep = Math.max(1, Math.floor(w / samplesPerLine));
    const samples: number[] = [];

    for (let y = 0; y < h; y += rowStep) {
      const rowOffset = y * w;
      for (let x = 0; x < w; x += colStep) {
        const idx = rowOffset + x;
        if (idx >= total) {
          break;
        }
        const value = Number((data as any)[idx]);
        if (Number.isFinite(value)) {
          samples.push(value);
          if (samples.length >= samplesGoal) {
            return samples;
          }
        }
      }
    }

    if (!samples.length) {
      return samples;
    }

    if (samples.length < Math.min(samplesGoal, 64)) {
      const stride = Math.max(1, Math.floor(total / samplesGoal));
      for (let i = 0; i < total; i += stride) {
        const value = Number((data as any)[i]);
        if (Number.isFinite(value)) {
          samples.push(value);
          if (samples.length >= samplesGoal) {
            break;
          }
        }
      }
    }

    return samples;
  }

  function estimateSlopeWithClipping(sorted: number[]): number {
    const n = sorted.length;
    if (n < 8) {
      return 0;
    }

    const good = new Uint8Array(n);
    good.fill(1);
    const minGood = Math.max(8, Math.floor(n * 0.5));
    let slope = 0;

    for (let iter = 0; iter < 6; iter += 1) {
      let count = 0;
      let sumX = 0;
      let sumY = 0;
      let sumXX = 0;
      let sumXY = 0;

      for (let i = 0; i < n; i += 1) {
        if (!good[i]) {
          continue;
        }
        const x = i;
        const y = sorted[i];
        count += 1;
        sumX += x;
        sumY += y;
        sumXX += x * x;
        sumXY += x * y;
      }

      if (count < 2) {
        break;
      }

      const denom = count * sumXX - sumX * sumX;
      if (!Number.isFinite(denom) || Math.abs(denom) < 1e-12) {
        break;
      }

      slope = (count * sumXY - sumX * sumY) / denom;
      const intercept = (sumY - slope * sumX) / count;

      let residualSum = 0;
      for (let i = 0; i < n; i += 1) {
        if (!good[i]) {
          continue;
        }
        const model = intercept + slope * i;
        const residual = sorted[i] - model;
        residualSum += residual * residual;
      }

      const sigma = Math.sqrt(residualSum / Math.max(1, count - 2));
      if (!Number.isFinite(sigma) || sigma <= 0) {
        break;
      }

      const threshold = 2.5 * sigma;
      let changed = 0;
      let keep = 0;
      for (let i = 0; i < n; i += 1) {
        if (!good[i]) {
          continue;
        }
        const model = intercept + slope * i;
        const residual = sorted[i] - model;
        if (Math.abs(residual) > threshold) {
          good[i] = 0;
          changed += 1;
        } else {
          keep += 1;
        }
      }

      if (!changed || keep < minGood) {
        break;
      }
    }

    return Number.isFinite(slope) ? slope : 0;
  }

  export function computeZscaleRange(
    data: ArrayLike<number>,
    width: number,
    height: number,
    options: any
  ): { z1: number; z2: number; samples: number; algorithm: string } {
    const contrastRaw = FixiRustAdapterShared.toFiniteNumber(options && options.contrast, 0.25);
    const contrast = contrastRaw > 0 ? contrastRaw : 0.25;
    const numsamples = FixiRustAdapterShared.clampInteger(
      FixiRustAdapterShared.toFiniteNumber(options && options.numsamples, 600),
      8,
      1000000
    );
    const perline = FixiRustAdapterShared.clampInteger(
      FixiRustAdapterShared.toFiniteNumber(options && options.perline, 120),
      1,
      Math.max(1, width)
    );
    const sampled = sampleZscaleValues(data, width, height, numsamples, perline);

    if (!sampled.length) {
      return { z1: 0, z2: 0, samples: 0, algorithm: "fixi-zscale-v1" };
    }

    sampled.sort((a, b) => a - b);
    const n = sampled.length;
    const zmin = sampled[0];
    const zmax = sampled[n - 1];

    if (n < 16 || !Number.isFinite(zmin) || !Number.isFinite(zmax) || zmin === zmax) {
      return { z1: zmin, z2: zmax, samples: n, algorithm: "fixi-zscale-v1" };
    }

    const center = Math.floor((n - 1) / 2);
    const median = sampled[center];
    let slope = estimateSlopeWithClipping(sampled);

    if (!Number.isFinite(slope) || slope === 0) {
      const q1i = Math.floor((n - 1) * 0.25);
      const q3i = Math.floor((n - 1) * 0.75);
      slope = (sampled[q3i] - sampled[q1i]) / Math.max(1, q3i - q1i);
    }

    if (!Number.isFinite(slope) || slope === 0) {
      slope = (zmax - zmin) / Math.max(1, n - 1);
    }

    let z1 = median - (center * slope) / contrast;
    let z2 = median + ((n - center - 1) * slope) / contrast;

    if (!Number.isFinite(z1) || !Number.isFinite(z2)) {
      z1 = zmin;
      z2 = zmax;
    }

    if (z1 > z2) {
      const tmp = z1;
      z1 = z2;
      z2 = tmp;
    }

    z1 = Math.max(zmin, Math.min(zmax, z1));
    z2 = Math.max(zmin, Math.min(zmax, z2));

    if (z1 === z2) {
      z1 = zmin;
      z2 = zmax;
    }

    return { z1, z2, samples: n, algorithm: "fixi-zscale-v1" };
  }
}
