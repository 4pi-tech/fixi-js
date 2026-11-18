//! Rice decoder for the `RICE_1` tiled-image codec.
//!
//! Translated from `fits_rdecomp`, `fits_rdecomp_short` and
//! `fits_rdecomp_byte` in cfitsio's `ricecomp.c` (R. White, 1999-2009).
//! cfitsio is distributed under a permissive NASA / HEASARC licence; see
//! the notice in README.md ("Third-party code").
//!
//! Stream layout: the first pixel raw on `bytepix` big-endian bytes, then
//! blocks of `blocksize` pixels, each led by an `fsbits`-bit code `fs + 1`:
//! 0 means every difference in the block is zero, `fsmax + 1` means the
//! differences are stored raw on `8 * bytepix` bits, anything else means
//! Rice-coded differences with `fs` low bits. Differences are zig-zag mapped
//! and accumulate from the previous pixel, with wrap-around at the pixel
//! width.

/// Bit reader that errs, rather than reading garbage, past the end.
struct Bytes<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bytes<'_> {
    #[inline]
    fn next(&mut self) -> Result<u64, String> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| "hit end of compressed byte stream".to_string())?;
        self.pos += 1;
        Ok(b as u64)
    }
}

/// Number of significant bits of `b` (`nonzero_count` in cfitsio), b < 256.
#[inline]
fn significant_bits(b: u64) -> i32 {
    64 - b.leading_zeros() as i32
}

/// Decodes `nx` pixels of `bytepix` bytes (1, 2 or 4). Values are returned
/// with the signedness cfitsio gives them: unsigned for 1 byte, signed for
/// 2 and 4 bytes.
pub(crate) fn decode(
    input: &[u8],
    bytepix: usize,
    nx: usize,
    blocksize: usize,
) -> Result<Vec<i64>, String> {
    let (fsbits, fsmax, bbits): (i32, i32, i32) = match bytepix {
        1 => (3, 6, 8),
        2 => (4, 14, 16),
        4 => (5, 25, 32),
        other => return Err(format!("BYTEPIX = {} is not supported (1, 2 or 4)", other)),
    };
    if blocksize == 0 {
        return Err("BLOCKSIZE must be positive".to_string());
    }
    if input.len() < bytepix + 1 {
        return Err("compressed stream shorter than its first pixel".to_string());
    }
    let mask: u64 = (1u64 << bbits) - 1;
    let signed = |v: u64| -> i64 {
        match bytepix {
            1 => v as u8 as i64,
            2 => v as u16 as i16 as i64,
            _ => v as u32 as i32 as i64,
        }
    };

    let mut lastpix: u64 = input[..bytepix]
        .iter()
        .fold(0, |acc, &b| (acc << 8) | b as u64);
    let mut bytes = Bytes {
        data: input,
        pos: bytepix,
    };
    let mut out = Vec::with_capacity(nx);

    let mut b = bytes.next()?; // bit buffer
    let mut nbits: i32 = 8; // bits remaining in b
    let mut i = 0usize;
    while i < nx {
        // Block code: fs + 1 on fsbits bits.
        nbits -= fsbits;
        while nbits < 0 {
            b = (b << 8) | bytes.next()?;
            nbits += 8;
        }
        let fs = (b >> nbits) as i32 - 1;
        b &= (1u64 << nbits) - 1;

        let imax = (i + blocksize).min(nx);
        if fs < 0 {
            // Low entropy: all differences zero.
            while i < imax {
                out.push(signed(lastpix));
                i += 1;
            }
        } else if fs == fsmax {
            // High entropy: differences stored directly on bbits bits.
            while i < imax {
                let mut k = bbits - nbits;
                let mut diff: u64 = b << k;
                k -= 8;
                while k >= 0 {
                    b = bytes.next()?;
                    diff |= b << k;
                    k -= 8;
                }
                if nbits > 0 {
                    b = bytes.next()?;
                    diff |= b >> (-k);
                    b &= (1u64 << nbits) - 1;
                } else {
                    b = 0;
                }
                let diff = diff & mask;
                let diff = if diff & 1 == 0 {
                    diff >> 1
                } else {
                    !(diff >> 1) & mask
                };
                lastpix = diff.wrapping_add(lastpix) & mask;
                out.push(signed(lastpix));
                i += 1;
            }
        } else if fs > fsmax {
            return Err(format!(
                "invalid block code {} (maximum {})",
                fs + 1,
                fsmax + 1
            ));
        } else {
            // Rice-coded differences.
            while i < imax {
                while b == 0 {
                    nbits += 8;
                    b = bytes.next()?;
                }
                let nzero = nbits - significant_bits(b);
                nbits -= nzero + 1;
                b ^= 1u64 << nbits; // flip the leading one-bit
                nbits -= fs;
                while nbits < 0 {
                    b = (b << 8) | bytes.next()?;
                    nbits += 8;
                }
                let diff = ((nzero as u64).wrapping_shl(fs as u32) | (b >> nbits)) & mask;
                b &= (1u64 << nbits) - 1;
                let diff = if diff & 1 == 0 {
                    diff >> 1
                } else {
                    !(diff >> 1) & mask
                };
                lastpix = diff.wrapping_add(lastpix) & mask;
                out.push(signed(lastpix));
                i += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal MSB-first bit writer, to hand-craft streams.
    struct Writer {
        bytes: Vec<u8>,
        acc: u64,
        n: u32,
    }

    impl Writer {
        fn new(first: &[u8]) -> Self {
            Self {
                bytes: first.to_vec(),
                acc: 0,
                n: 0,
            }
        }
        fn put(&mut self, value: u64, bits: u32) {
            for k in (0..bits).rev() {
                self.acc = (self.acc << 1) | ((value >> k) & 1);
                self.n += 1;
                if self.n == 8 {
                    self.bytes.push(self.acc as u8);
                    self.acc = 0;
                    self.n = 0;
                }
            }
        }
        fn finish(mut self) -> Vec<u8> {
            if self.n > 0 {
                let pad = 8 - self.n;
                self.put(0, pad);
            }
            self.bytes
        }
    }

    fn zigzag(d: i64) -> u64 {
        if d >= 0 {
            (d as u64) << 1
        } else {
            ((-d - 1) as u64) << 1 | 1
        }
    }

    /// Rice-codes `values` with a fixed fs per block (test encoder).
    fn encode(values: &[i64], bytepix: usize, blocksize: usize, fs: Option<u32>) -> Vec<u8> {
        let (fsbits, fsmax, bbits) = match bytepix {
            1 => (3, 6, 8),
            2 => (4, 14, 16),
            _ => (5, 25, 32),
        };
        let mask = (1u64 << bbits) - 1;
        let first = (values[0] as u64) & mask;
        let mut w = Writer::new(&first.to_be_bytes()[8 - bytepix..]);
        let mut last = values[0];
        for block in values.chunks(blocksize) {
            let diffs: Vec<u64> = block
                .iter()
                .map(|&v| {
                    let d = ((v - last) as u64 & mask) as i64;
                    let d = if bytepix == 4 {
                        d as i32 as i64
                    } else if bytepix == 2 {
                        d as i16 as i64
                    } else {
                        d as i8 as i64
                    };
                    last = v;
                    zigzag(d) & mask
                })
                .collect();
            match fs {
                _ if diffs.iter().all(|&d| d == 0) => w.put(0, fsbits),
                None => {
                    w.put(fsmax as u64 + 1, fsbits);
                    for d in diffs {
                        w.put(d, bbits);
                    }
                }
                Some(fs) => {
                    w.put(fs as u64 + 1, fsbits);
                    for d in diffs {
                        let top = d >> fs;
                        w.put(0, top as u32);
                        w.put(1, 1);
                        w.put(d & ((1 << fs) - 1), fs);
                    }
                }
            }
        }
        w.finish()
    }

    #[test]
    fn all_zero_block() {
        for bytepix in [1usize, 2, 4] {
            let values = vec![7i64; 70];
            let stream = encode(&values, bytepix, 32, Some(2));
            assert_eq!(
                decode(&stream, bytepix, 70, 32).unwrap(),
                values,
                "bytepix {bytepix}"
            );
        }
    }

    #[test]
    fn raw_block() {
        let values: Vec<i64> = vec![-30000, 30000, -1, 0, 12345, -32768, 32767, 5];
        let stream = encode(&values, 2, 4, None);
        assert_eq!(decode(&stream, 2, values.len(), 4).unwrap(), values);
        let values: Vec<i64> = vec![i32::MIN as i64, i32::MAX as i64, 0, -7, 1 << 30];
        let stream = encode(&values, 4, 32, None);
        assert_eq!(decode(&stream, 4, values.len(), 32).unwrap(), values);
        let values: Vec<i64> = vec![0, 255, 3, 128, 127];
        let stream = encode(&values, 1, 32, None);
        assert_eq!(decode(&stream, 1, values.len(), 32).unwrap(), values);
    }

    #[test]
    fn normal_blocks_every_bytepix() {
        for (bytepix, fs) in [(1usize, 2u32), (2, 3), (4, 5)] {
            let values: Vec<i64> = (0..100).map(|i| 50 + ((i * 7) % 23) as i64 - 11).collect();
            let stream = encode(&values, bytepix, 32, Some(fs));
            assert_eq!(
                decode(&stream, bytepix, values.len(), 32).unwrap(),
                values,
                "bytepix {bytepix}"
            );
        }
    }

    #[test]
    fn short_stream_is_an_error_not_a_panic() {
        let values: Vec<i64> = (0..64).map(|i| i * 3).collect();
        let stream = encode(&values, 4, 32, Some(3));
        for cut in 0..stream.len() {
            assert!(decode(&stream[..cut], 4, 64, 32).is_err(), "cut at {cut}");
        }
        assert!(decode(&stream, 8, 64, 32).is_err());
    }
}
