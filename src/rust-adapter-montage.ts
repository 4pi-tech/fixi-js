namespace FixiRustAdapterMontage {
  function normalizeVirtualPath(input: any): { name: string; ext: string } {
    const raw = String(input || "").trim();
    const match = raw.match(/^([^\[]+)(?:\[(.+)\])?$/);
    if (!match) {
      return { name: raw, ext: "" };
    }
    return {
      name: String(match[1] || "").trim(),
      ext: String(match[2] || "").trim()
    };
  }

  function parseBinFromSection(section: any): number {
    const text = String(section || "").trim();
    if (!text) {
      return 1;
    }
    const parts = text.split(",");
    const last = parts[parts.length - 1] || "1";
    const n = Math.max(1, Math.floor(Number(last) || 1));
    return Number.isFinite(n) ? n : 1;
  }

  function resolveImageHduIndex(bytes: Uint8Array, extSpec: string): number {
    let parsed: FixiHduSummary[];
    try {
      parsed = JSON.parse(FixiWasmRuntime.parseSummary(bytes, false)).hdus || [];
    } catch (_error) {
      return 0;
    }
    if (!parsed.length) {
      return 0;
    }
    const isImage = (hdu: FixiHduSummary) => hdu.kind === "image" || hdu.kind === "compressed-image";

    const ext = String(extSpec || "").trim();
    if (!ext) {
      const firstImage = parsed.find(isImage);
      return firstImage ? firstImage.index : parsed[0].index;
    }

    if (/^\d+$/.test(ext)) {
      const n = Number(ext);
      if (n >= 0 && n < parsed.length) {
        return n;
      }
      if (n > 0 && n - 1 < parsed.length) {
        return n - 1;
      }
    }

    const byName = parsed.find((hdu) => String(hdu.extname || "").toLowerCase() === ext.toLowerCase());
    if (byName) {
      return byName.index;
    }

    const firstImage = parsed.find(isImage);
    return firstImage ? firstImage.index : parsed[0].index;
  }

  function binImage2d(data: Float32Array, width: number, height: number, bin: number): { data: Float32Array; width: number; height: number } {
    const b = Math.max(1, bin);
    if (b === 1) {
      return { data, width, height };
    }

    const outW = Math.max(1, Math.floor(width / b));
    const outH = Math.max(1, Math.floor(height / b));
    const out = new Float32Array(outW * outH);
    const scale = 1 / (b * b);

    for (let oy = 0; oy < outH; oy += 1) {
      for (let ox = 0; ox < outW; ox += 1) {
        let sum = 0;
        const baseY = oy * b;
        const baseX = ox * b;
        for (let by = 0; by < b; by += 1) {
          const iy = baseY + by;
          const row = iy * width;
          for (let bx = 0; bx < b; bx += 1) {
            const ix = baseX + bx;
            sum += data[row + ix] || 0;
          }
        }
        out[oy * outW + ox] = sum * scale;
      }
    }

    return { data: out, width: outW, height: outH };
  }

  function fitCard(line: string): string {
    const card = String(line || "").slice(0, 80);
    return card + " ".repeat(80 - card.length);
  }

  function fitLogicalCard(key: string, value: boolean): string {
    const rhs = value ? "T" : "F";
    return fitCard(`${String(key).padEnd(8, " ")}= ${rhs.toString().padStart(20, " ")}`);
  }

  function fitIntCard(key: string, value: number): string {
    return fitCard(`${String(key).padEnd(8, " ")}= ${String(Math.trunc(value)).padStart(20, " ")}`);
  }

  function makeImageFits(data: Float32Array, width: number, height: number): Uint8Array {
    const cards = [
      fitLogicalCard("SIMPLE", true),
      fitIntCard("BITPIX", -32),
      fitIntCard("NAXIS", 2),
      fitIntCard("NAXIS1", width),
      fitIntCard("NAXIS2", height),
      fitLogicalCard("EXTEND", true),
      fitCard("END")
    ];
    const headerRaw = cards.join("");
    const headerPad = (2880 - (headerRaw.length % 2880)) % 2880;
    const headerLen = headerRaw.length + headerPad;
    const dataLen = width * height * 4;
    const dataPad = (2880 - (dataLen % 2880)) % 2880;

    const out = new Uint8Array(headerLen + dataLen + dataPad);
    const enc = new TextEncoder().encode(headerRaw + " ".repeat(headerPad));
    out.set(enc, 0);

    const view = new DataView(out.buffer, out.byteOffset + headerLen, dataLen);
    for (let i = 0; i < data.length; i += 1) {
      view.setFloat32(i * 4, data[i], false);
    }

    return out;
  }

  export function imsection(iname: any, oname: any, section: any, _filter: any): number {
    try {
      const inPath = normalizeVirtualPath(iname);
      const outPath = String(oname || "").trim();
      if (!inPath.name || !outPath) {
        return -1;
      }

      const bytes = FixiRustAdapterVfs.vread(inPath.name, "binary") as Uint8Array | null;
      if (!bytes || !bytes.length) {
        return -1;
      }

      const bin = parseBinFromSection(section);
      if (bin <= 1) {
        FixiRustAdapterVfs.vfile(outPath, bytes);
        return 0;
      }

      const hduIndex = resolveImageHduIndex(bytes, inPath.ext);
      const extracted = FixiWasmRuntime.extractImage(bytes, hduIndex, false);

      let width = 0;
      let height = 0;
      if (extracted.metaJson) {
        const meta = JSON.parse(extracted.metaJson);
        const axes = Array.isArray(meta && meta.axes) ? meta.axes : [];
        width = Number(axes[0] || 0);
        height = Number(axes[1] || 0);
      }
      if (!width || !height) {
        return -1;
      }

      const binned = binImage2d(extracted.image, width, height, bin);
      const outFits = makeImageFits(binned.data, binned.width, binned.height);
      FixiRustAdapterVfs.vfile(outPath, outFits);
      return 0;
    } catch (_error) {
      return -1;
    }
  }
}
