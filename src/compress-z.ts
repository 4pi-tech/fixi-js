namespace FixiCompressZ {
  // ---------------------------------------------------------------------
  // Unix `compress` (.Z, LZW) decoding: how ESO's archive and many older
  // archives serve FITS files (*.fits.Z). Neither the browser's
  // DecompressionStream nor Node's zlib reads it. Follows ncompress: codes
  // of 9 to `maxbits` bits, least significant bit first, written in groups
  // of eight; in block mode code 256 clears the table. When the code size
  // changes (or on a clear) the rest of the current group of eight codes is
  // padding, counted from where that code size began.
  // ---------------------------------------------------------------------

  /** Whether the bytes start with the `compress` magic number (1F 9D). */
  export function isCompressZ(bytes: Uint8Array): boolean {
    return bytes.length >= 3 && bytes[0] === 0x1f && bytes[1] === 0x9d;
  }

  export function decompress(input: Uint8Array): Uint8Array {
    if (!isCompressZ(input)) {
      throw new Error("not a .Z (compress) file");
    }
    const maxbits = input[2] & 0x1f;
    const block = (input[2] & 0x80) !== 0;
    if (maxbits < 9 || maxbits > 16) {
      throw new Error(".Z: unsupported code size " + maxbits);
    }
    const maxmaxcode = 1 << maxbits;
    const prefix = new Uint32Array(maxmaxcode);
    const suffix = new Uint8Array(maxmaxcode);
    for (let i = 0; i < 256; i += 1) {
      suffix[i] = i;
    }
    const stack = new Uint8Array(maxmaxcode);

    let out = new Uint8Array(Math.max(1024, input.length * 4));
    let olen = 0;
    const grow = (need: number) => {
      if (olen + need <= out.length) {
        return;
      }
      let size = out.length * 2;
      while (size < olen + need) {
        size *= 2;
      }
      const next = new Uint8Array(size);
      next.set(out.subarray(0, olen));
      out = next;
    };

    const HEADER = 3 * 8;
    const inbits = input.length * 8;
    let nbits = 9;
    let maxcode = (1 << nbits) - 1;
    let freeEnt = block ? 257 : 256;
    let posbits = HEADER;
    let oldcode = -1;
    let finchar = 0;

    // Skip to the end of the current group of eight codes.
    let segment = HEADER;
    const toNextGroup = () => {
      const group = nbits * 8;
      posbits = segment + Math.ceil((posbits - segment) / group) * group;
      segment = posbits;
    };

    for (;;) {
      if (freeEnt > maxcode && nbits < maxbits) {
        toNextGroup();
        nbits += 1;
        maxcode = nbits === maxbits ? maxmaxcode : (1 << nbits) - 1;
      }
      if (posbits + nbits > inbits) {
        break;
      }
      const p = posbits >> 3;
      const word = input[p] | (input[p + 1] << 8) | ((p + 2 < input.length ? input[p + 2] : 0) << 16);
      let code = (word >>> (posbits & 7)) & ((1 << nbits) - 1);
      posbits += nbits;

      if (oldcode === -1) {
        if (code >= 256) {
          throw new Error(".Z: corrupt data (first code)");
        }
        oldcode = finchar = code;
        grow(1);
        out[olen++] = code;
        continue;
      }
      if (code === 256 && block) {
        toNextGroup();
        freeEnt = 256;
        nbits = 9;
        maxcode = (1 << nbits) - 1;
        continue;
      }
      const incode = code;
      let sp = 0;
      if (code >= freeEnt) {
        // The code being defined (KwKwK).
        if (code > freeEnt) {
          throw new Error(".Z: corrupt data");
        }
        stack[sp++] = finchar;
        code = oldcode;
      }
      while (code >= 256) {
        stack[sp++] = suffix[code];
        code = prefix[code];
      }
      finchar = suffix[code];
      stack[sp++] = finchar;
      grow(sp);
      while (sp > 0) {
        out[olen++] = stack[--sp];
      }
      if (freeEnt < maxmaxcode) {
        prefix[freeEnt] = oldcode;
        suffix[freeEnt] = finchar;
        freeEnt += 1;
      }
      oldcode = incode;
    }
    return out.slice(0, olen);
  }
}
