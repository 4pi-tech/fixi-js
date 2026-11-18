//! H-compress decoder for the `HCOMPRESS_1` tiled-image codec.
//!
//! Translated from cfitsio's `fits_hdecompress.c` (R. White, STScI; see
//! README.md "Third-party code"): `decode`, `dodecode`, `qtree_decode`,
//! `qtree_expand`, `qtree_copy`, `qtree_bitins`, `read_bdirect`,
//! `input_huffman`, the bit-input routines, `undigitize`, `hinv`,
//! `unshuffle` and `hsmooth`.
//!
//! The stream holds the H-transform of a 2-D tile, quadtree-coded bit plane
//! by bit plane in each of the four coefficient quadrants, followed by the
//! sign bits. Decoding reverses each step; `scale > 1` means lossy
//! (coefficients were divided by `scale`), and smoothing then interpolates
//! the lost precision.
//!
//! cfitsio decodes 8- and 16-bit images in `int` and everything else in
//! `long long`. Here everything is `i64`, except that the pixel sum stored
//! in the stream is truncated to 32 bits for 8/16-bit images, as cfitsio's
//! `int` path does.

/// Bit input over the compressed bytes; errs past the end.
struct Input<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u32,
    bits: i32,
}

impl Input<'_> {
    fn byte(&mut self) -> Result<u32, String> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| "hit end of compressed byte stream".to_string())?;
        self.pos += 1;
        Ok(b as u32)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut out = [0u8; N];
        for b in out.iter_mut() {
            *b = self.byte()? as u8;
        }
        Ok(out)
    }

    fn start_bits(&mut self) {
        self.bits = 0;
    }

    fn bit(&mut self) -> Result<u32, String> {
        if self.bits == 0 {
            self.buffer = self.byte()?;
            self.bits = 8;
        }
        self.bits -= 1;
        Ok((self.buffer >> self.bits) & 1)
    }

    /// `n` <= 8 bits.
    fn nbits(&mut self, n: i32) -> Result<u32, String> {
        if self.bits < n {
            self.buffer = ((self.buffer << 8) | self.byte()?) & 0xffff;
            self.bits += 8;
        }
        self.bits -= n;
        Ok((self.buffer >> self.bits) & ((1 << n) - 1))
    }

    fn nybble(&mut self) -> Result<u8, String> {
        Ok(self.nbits(4)? as u8)
    }

    fn huffman(&mut self) -> Result<u8, String> {
        let c = self.nbits(3)?;
        if c < 4 {
            return Ok(1 << c);
        }
        let c = self.bit()? | (c << 1);
        match c {
            8 => return Ok(3),
            9 => return Ok(5),
            10 => return Ok(10),
            11 => return Ok(12),
            12 => return Ok(15),
            _ => {}
        }
        let c = self.bit()? | (c << 1);
        match c {
            26 => return Ok(6),
            27 => return Ok(7),
            28 => return Ok(9),
            29 => return Ok(11),
            30 => return Ok(13),
            _ => {}
        }
        let c = self.bit()? | (c << 1);
        Ok(if c == 62 { 0 } else { 14 })
    }
}

/// log2 of `n` rounded up (0 for n <= 1).
fn ceil_log2(n: usize) -> u32 {
    if n <= 1 {
        0
    } else {
        usize::BITS - (n - 1).leading_zeros()
    }
}

/// Decodes one tile. `expected` is (slow, fast) axis lengths of the tile;
/// `narrow` selects cfitsio's 32-bit path (8/16-bit images). Returns pixels
/// in FITS order (fast axis first).
pub(crate) fn decode(
    input: &[u8],
    expected: (usize, usize),
    smooth: bool,
    narrow: bool,
) -> Result<Vec<i64>, String> {
    let mut r = Input {
        data: input,
        pos: 0,
        buffer: 0,
        bits: 0,
    };
    if r.bytes::<2>()? != [0xDD, 0x99] {
        return Err("bad H-compress magic".to_string());
    }
    let nx = i32::from_be_bytes(r.bytes::<4>()?);
    let ny = i32::from_be_bytes(r.bytes::<4>()?);
    let scale = i32::from_be_bytes(r.bytes::<4>()?) as i64;
    if nx <= 0 || ny <= 0 || (nx as usize, ny as usize) != expected {
        return Err(format!(
            "stream is {}x{}, tile is {}x{}",
            nx, ny, expected.0, expected.1
        ));
    }
    let (nx, ny) = (nx as usize, ny as usize);
    let sumall = i64::from_be_bytes(r.bytes::<8>()?);
    let nbitplanes = r.bytes::<3>()?;

    let mut a = vec![0i64; nx * ny];
    dodecode(&mut r, &mut a, nx, ny, nbitplanes)?;
    a[0] = if narrow { sumall as i32 as i64 } else { sumall };

    // undigitize
    if scale > 1 {
        a.iter_mut().for_each(|v| *v = v.wrapping_mul(scale));
    }
    hinv(&mut a, nx, ny, smooth, scale);
    Ok(a)
}

fn dodecode(
    r: &mut Input,
    a: &mut [i64],
    nx: usize,
    ny: usize,
    nbitplanes: [u8; 3],
) -> Result<(), String> {
    let nx2 = nx.div_ceil(2);
    let ny2 = ny.div_ceil(2);
    r.start_bits();
    qtree_decode(r, a, 0, ny, nx2, ny2, nbitplanes[0])?;
    qtree_decode(r, a, ny2, ny, nx2, ny / 2, nbitplanes[1])?;
    qtree_decode(r, a, ny * nx2, ny, nx / 2, ny2, nbitplanes[1])?;
    qtree_decode(r, a, ny * nx2 + ny2, ny, nx / 2, ny / 2, nbitplanes[2])?;
    if r.nybble()? != 0 {
        return Err("bad bit plane values".to_string());
    }
    // Sign bits.
    r.start_bits();
    for v in a.iter_mut() {
        if *v != 0 && r.bit()? != 0 {
            *v = -*v;
        }
    }
    Ok(())
}

/// Decodes `nbitplanes` bit planes of the `nqx` x `nqy` block of `a` that
/// starts at `base`, rows of length `n`.
fn qtree_decode(
    r: &mut Input,
    a: &mut [i64],
    base: usize,
    n: usize,
    nqx: usize,
    nqy: usize,
    nbitplanes: u8,
) -> Result<(), String> {
    if nbitplanes > 62 {
        return Err(format!("{} bit planes", nbitplanes));
    }
    let log2n = ceil_log2(nqx.max(nqy));
    let nqx2 = nqx.div_ceil(2);
    let nqy2 = nqy.div_ceil(2);
    let mut scratch = vec![0u8; (nqx2 * nqy2).max(1)];
    for bit in (0..nbitplanes as u32).rev() {
        match r.nybble()? {
            0 => {
                // Bit map written directly, 4 pixels per nybble.
                for s in scratch.iter_mut().take(nqx2 * nqy2) {
                    *s = r.nybble()?;
                }
            }
            0xf => {
                // Quadtree-coded: log2n expansions.
                scratch[0] = r.huffman()?;
                let (mut nx, mut ny, mut nfx, mut nfy) = (1usize, 1usize, nqx, nqy);
                let mut c = 1usize << log2n;
                for _ in 1..log2n {
                    c >>= 1;
                    nx <<= 1;
                    ny <<= 1;
                    if nfx <= c {
                        nx -= 1;
                    } else {
                        nfx -= c;
                    }
                    if nfy <= c {
                        ny -= 1;
                    } else {
                        nfy -= c;
                    }
                    qtree_expand(r, &mut scratch, nx, ny)?;
                }
            }
            _ => return Err("bad quadtree format code".to_string()),
        }
        qtree_bitins(&scratch, nqx, nqy, a, base, n, bit);
    }
    Ok(())
}

fn qtree_expand(r: &mut Input, b: &mut [u8], nx: usize, ny: usize) -> Result<(), String> {
    qtree_copy(b, nx, ny, ny);
    for i in (0..nx * ny).rev() {
        if b[i] != 0 {
            b[i] = r.huffman()?;
        }
    }
    Ok(())
}

/// Expands the 4-bit values of `b[(nx+1)/2, (ny+1)/2]` in place to
/// `b[nx, ny]` (row length `n`), one bit per pixel of each 2x2 block.
fn qtree_copy(b: &mut [u8], nx: usize, ny: usize, n: usize) {
    let nx2 = nx.div_ceil(2);
    let ny2 = ny.div_ceil(2);
    if nx2 == 0 || ny2 == 0 {
        return;
    }
    // Spread the values out to b[2i, 2j], from the end since b is shared.
    let mut k = ny2 * nx2;
    for i in (0..nx2).rev() {
        for j in (0..ny2).rev() {
            k -= 1;
            b[2 * (n * i + j)] = b[k];
        }
    }
    let mut i = 0;
    while i + 1 < nx {
        let mut s00 = n * i;
        let mut s10 = s00 + n;
        let mut j = 0;
        while j + 1 < ny {
            let v = b[s00];
            b[s10 + 1] = v & 1;
            b[s10] = (v >> 1) & 1;
            b[s00 + 1] = (v >> 2) & 1;
            b[s00] = (v >> 3) & 1;
            s00 += 2;
            s10 += 2;
            j += 2;
        }
        if j < ny {
            b[s10] = (b[s00] >> 1) & 1;
            b[s00] = (b[s00] >> 3) & 1;
        }
        i += 2;
    }
    if i < nx {
        let mut s00 = n * i;
        let mut j = 0;
        while j + 1 < ny {
            b[s00 + 1] = (b[s00] >> 2) & 1;
            b[s00] = (b[s00] >> 3) & 1;
            s00 += 2;
            j += 2;
        }
        if j < ny {
            b[s00] = (b[s00] >> 3) & 1;
        }
    }
}

/// Inserts the 2x2-expanded 4-bit values of `a` into bit plane `bit` of the
/// `nx` x `ny` block of `b` at `base` (row length `n`).
fn qtree_bitins(a: &[u8], nx: usize, ny: usize, b: &mut [i64], base: usize, n: usize, bit: u32) {
    let plane = 1i64 << bit;
    let mut k = 0;
    let mut i = 0;
    while i + 1 < nx {
        let mut s00 = base + n * i;
        let mut j = 0;
        while j + 1 < ny {
            let v = a[k];
            if v & 8 != 0 {
                b[s00] |= plane;
            }
            if v & 4 != 0 {
                b[s00 + 1] |= plane;
            }
            if v & 2 != 0 {
                b[s00 + n] |= plane;
            }
            if v & 1 != 0 {
                b[s00 + n + 1] |= plane;
            }
            s00 += 2;
            k += 1;
            j += 2;
        }
        if j < ny {
            let v = a[k];
            if v & 8 != 0 {
                b[s00] |= plane;
            }
            if v & 2 != 0 {
                b[s00 + n] |= plane;
            }
            k += 1;
        }
        i += 2;
    }
    if i < nx {
        let mut s00 = base + n * i;
        let mut j = 0;
        while j + 1 < ny {
            let v = a[k];
            if v & 8 != 0 {
                b[s00] |= plane;
            }
            if v & 4 != 0 {
                b[s00 + 1] |= plane;
            }
            s00 += 2;
            k += 1;
            j += 2;
        }
        if j < ny && a[k] & 8 != 0 {
            b[s00] |= plane;
        }
    }
}

/// Interleaves the two halves of `n` elements at stride `n2` from `base`.
fn unshuffle(a: &mut [i64], base: usize, n: usize, n2: usize, tmp: &mut [i64]) {
    let nhalf = n.div_ceil(2);
    for (t, i) in (nhalf..n).enumerate() {
        tmp[t] = a[base + n2 * i];
    }
    for i in (0..nhalf).rev() {
        a[base + 2 * n2 * i] = a[base + n2 * i];
    }
    for (t, i) in (1..n).step_by(2).enumerate() {
        a[base + n2 * i] = tmp[t];
    }
}

/// Inverse H-transform of `a[nx, ny]` (ny fastest), in place.
fn hinv(a: &mut [i64], nx: usize, ny: usize, smooth: bool, scale: i64) {
    let nmax = nx.max(ny);
    let log2n = ceil_log2(nmax);
    let mut tmp = vec![0i64; nmax.div_ceil(2)];

    if log2n == 0 {
        // A single pixel: nothing to invert (cfitsio shifts by -1 here,
        // which is undefined; the stored sum is the pixel).
        return;
    }
    let mut shift = 1;
    let mut bit0: i64 = 1 << (log2n - 1);
    let mut bit1 = bit0 << 1;
    let bit2 = bit0 << 2;
    let mut mask0 = -bit0;
    let mut mask1 = mask0 << 1;
    let mask2 = mask0 << 2;
    let mut prnd0 = bit0 >> 1;
    let mut prnd1 = bit1 >> 1;
    let prnd2 = bit2 >> 1;
    let mut nrnd0 = prnd0 - 1;
    let mut nrnd1 = prnd1 - 1;
    let nrnd2 = prnd2 - 1;

    let round = |v: i64, p: i64, n: i64, m: i64| (v + if v >= 0 { p } else { n }) & m;

    // h0 to a multiple of bit2.
    a[0] = round(a[0], prnd2, nrnd2, mask2);

    let (mut nxtop, mut nytop, mut nxf, mut nyf) = (1usize, 1usize, nx, ny);
    let mut c = 1usize << log2n;
    for k in (0..log2n).rev() {
        c >>= 1;
        nxtop <<= 1;
        nytop <<= 1;
        if nxf <= c {
            nxtop -= 1;
        } else {
            nxf -= c;
        }
        if nyf <= c {
            nytop -= 1;
        } else {
            nyf -= c;
        }
        if k == 0 {
            nrnd0 = 0;
            shift = 2;
        }
        for i in 0..nxtop {
            unshuffle(a, ny * i, nytop, 1, &mut tmp);
        }
        for j in 0..nytop {
            unshuffle(a, j, nxtop, ny, &mut tmp);
        }
        if smooth {
            hsmooth(a, nxtop, nytop, ny, scale);
        }
        let oddx = nxtop % 2;
        let oddy = nytop % 2;
        let mut i = 0;
        while i < nxtop - oddx {
            let mut s00 = ny * i;
            let mut s10 = s00 + ny;
            let mut j = 0;
            while j < nytop - oddy {
                let mut h0 = a[s00];
                let mut hx = a[s10];
                let mut hy = a[s00 + 1];
                let mut hc = a[s10 + 1];
                hx = round(hx, prnd1, nrnd1, mask1);
                hy = round(hy, prnd1, nrnd1, mask1);
                hc = round(hc, prnd0, nrnd0, mask0);
                let lowbit0 = hc & bit0;
                hx = if hx >= 0 { hx - lowbit0 } else { hx + lowbit0 };
                hy = if hy >= 0 { hy - lowbit0 } else { hy + lowbit0 };
                let lowbit1 = (hc ^ hx ^ hy) & bit1;
                h0 = if h0 >= 0 {
                    h0 + lowbit0 - lowbit1
                } else {
                    h0 + if lowbit0 == 0 {
                        lowbit1
                    } else {
                        lowbit0 - lowbit1
                    }
                };
                a[s10 + 1] = (h0 + hx + hy + hc) >> shift;
                a[s10] = (h0 + hx - hy - hc) >> shift;
                a[s00 + 1] = (h0 - hx + hy - hc) >> shift;
                a[s00] = (h0 - hx - hy + hc) >> shift;
                s00 += 2;
                s10 += 2;
                j += 2;
            }
            if oddy == 1 {
                let mut h0 = a[s00];
                let hx = round(a[s10], prnd1, nrnd1, mask1);
                let lowbit1 = hx & bit1;
                h0 = if h0 >= 0 { h0 - lowbit1 } else { h0 + lowbit1 };
                a[s10] = (h0 + hx) >> shift;
                a[s00] = (h0 - hx) >> shift;
            }
            i += 2;
        }
        if oddx == 1 {
            let mut s00 = ny * i;
            let mut j = 0;
            while j < nytop - oddy {
                let mut h0 = a[s00];
                let hy = round(a[s00 + 1], prnd1, nrnd1, mask1);
                let lowbit1 = hy & bit1;
                h0 = if h0 >= 0 { h0 - lowbit1 } else { h0 + lowbit1 };
                a[s00 + 1] = (h0 + hy) >> shift;
                a[s00] = (h0 - hy) >> shift;
                s00 += 2;
                j += 2;
            }
            if oddy == 1 {
                a[s00] >>= shift;
            }
        }
        // Halve the masks and rounding values.
        bit1 = bit0;
        bit0 >>= 1;
        mask1 = mask0;
        mask0 >>= 1;
        prnd1 = prnd0;
        prnd0 >>= 1;
        nrnd1 = nrnd0;
        nrnd0 = prnd0 - 1;
    }
}

/// Smooths the H-transform coefficients of the `nxtop` x `nytop` block
/// (row length `ny`) within the precision lost to `scale`.
fn hsmooth(a: &mut [i64], nxtop: usize, nytop: usize, ny: usize, scale: i64) {
    let smax = scale >> 1;
    if smax <= 0 {
        return;
    }
    let ny2 = ny << 1;
    let limit = |s: i64, shift: u32| {
        let s = if s >= 0 {
            s >> shift
        } else {
            (s + (1 << shift) - 1) >> shift
        };
        s.clamp(-smax, smax)
    };

    // x differences hx
    let mut i = 2;
    while i + 2 < nxtop {
        let mut s00 = ny * i;
        let mut s10 = s00 + ny;
        let mut j = 0;
        while j < nytop {
            let hm = a[s00 - ny2];
            let h0 = a[s00];
            let hp = a[s00 + ny2];
            let mut diff = hp - hm;
            let dmax = (hp - h0).min(h0 - hm).max(0) << 2;
            let dmin = (hp - h0).max(h0 - hm).min(0) << 2;
            if dmin < dmax {
                diff = diff.min(dmax).max(dmin);
                let s = limit(diff - (a[s10] << 3), 3);
                a[s10] += s;
            }
            s00 += 2;
            s10 += 2;
            j += 2;
        }
        i += 2;
    }
    // y differences hy
    let mut i = 0;
    while i < nxtop {
        let mut s00 = ny * i + 2;
        let mut j = 2;
        while j + 2 < nytop {
            let hm = a[s00 - 2];
            let h0 = a[s00];
            let hp = a[s00 + 2];
            let mut diff = hp - hm;
            let dmax = (hp - h0).min(h0 - hm).max(0) << 2;
            let dmin = (hp - h0).max(h0 - hm).min(0) << 2;
            if dmin < dmax {
                diff = diff.min(dmax).max(dmin);
                let s = limit(diff - (a[s00 + 1] << 3), 3);
                a[s00 + 1] += s;
            }
            s00 += 2;
            j += 2;
        }
        i += 2;
    }
    // curvature hc
    let mut i = 2;
    while i + 2 < nxtop {
        let mut s00 = ny * i + 2;
        let mut s10 = s00 + ny;
        let mut j = 2;
        while j + 2 < nytop {
            let hmm = a[s00 - ny2 - 2];
            let hpm = a[s00 + ny2 - 2];
            let hmp = a[s00 - ny2 + 2];
            let hpp = a[s00 + ny2 + 2];
            let h0 = a[s00];
            let mut diff = hpp + hmm - hmp - hpm;
            let hx2 = a[s10] << 1;
            let hy2 = a[s00 + 1] << 1;
            let m1 = ((hpp - h0).max(0) - hx2 - hy2).min((h0 - hpm).max(0) + hx2 - hy2);
            let m2 = ((h0 - hmp).max(0) - hx2 + hy2).min((hmm - h0).max(0) + hx2 + hy2);
            let dmax = m1.min(m2) << 4;
            let m1 = ((hpp - h0).min(0) - hx2 - hy2).max((h0 - hpm).min(0) + hx2 - hy2);
            let m2 = ((h0 - hmp).min(0) - hx2 + hy2).max((hmm - h0).min(0) + hx2 + hy2);
            let dmin = m1.max(m2) << 4;
            if dmin < dmax {
                diff = diff.min(dmax).max(dmin);
                let s = limit(diff - (a[s10 + 1] << 6), 6);
                a[s10 + 1] += s;
            }
            s00 += 2;
            s10 += 2;
            j += 2;
        }
        i += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceil_log2_matches_cfitsio() {
        // cfitsio: round(log2 n), plus one if n is still larger.
        for n in 1usize..5000 {
            let mut l = ((n as f32).ln() / 2f64.ln() as f32 + 0.5) as u32;
            if n > (1 << l) {
                l += 1;
            }
            assert_eq!(ceil_log2(n), l, "n = {n}");
        }
    }

    #[test]
    fn unshuffle_interleaves_halves() {
        let mut a = vec![0, 2, 4, 1, 3];
        let mut tmp = vec![0; 3];
        unshuffle(&mut a, 0, 5, 1, &mut tmp);
        assert_eq!(a, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn huffman_codes_round_trip() {
        // (code bits, length) -> value, from the table in input_huffman.
        let table: [(u32, u32, u8); 16] = [
            (0b000, 3, 1),
            (0b001, 3, 2),
            (0b010, 3, 4),
            (0b011, 3, 8),
            (0b1000, 4, 3),
            (0b1001, 4, 5),
            (0b1010, 4, 10),
            (0b1011, 4, 12),
            (0b1100, 4, 15),
            (0b11010, 5, 6),
            (0b11011, 5, 7),
            (0b11100, 5, 9),
            (0b11101, 5, 11),
            (0b11110, 5, 13),
            (0b111110, 6, 0),
            (0b111111, 6, 14),
        ];
        for (code, len, value) in table {
            let byte = (code << (8 - len)) as u8;
            let data = [byte, 0];
            let mut r = Input {
                data: &data,
                pos: 0,
                buffer: 0,
                bits: 0,
            };
            assert_eq!(r.huffman().unwrap(), value, "code {code:b}");
        }
    }

    #[test]
    fn bad_streams_are_errors() {
        assert!(decode(&[], (1, 1), false, true).is_err());
        assert!(decode(&[0xDD, 0x98, 0, 0], (1, 1), false, true).is_err());
        let mut header = vec![0xDD, 0x99];
        header.extend(4i32.to_be_bytes());
        header.extend(4i32.to_be_bytes());
        header.extend(1i32.to_be_bytes());
        assert!(decode(&header, (4, 5), false, true)
            .unwrap_err()
            .contains("tile is 4x5"));
        for cut in 0..header.len() {
            assert!(decode(&header[..cut], (4, 4), false, true).is_err());
        }
    }
}
