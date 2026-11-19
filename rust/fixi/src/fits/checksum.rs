//! The FITS checksum convention (FITS 4.0, appendix J): `DATASUM` is the
//! 32-bit ones' complement sum of the data blocks, `CHECKSUM` a 16-character
//! ASCII encoding that makes the whole HDU sum to -0 (all ones).

/// Ones' complement sum of big-endian 32-bit words, added to `start`.
/// `bytes.len()` must be a multiple of 4 (FITS blocks are).
pub(crate) fn sum32(bytes: &[u8], start: u32) -> u32 {
    let (words, rest) = bytes.as_chunks::<4>();
    debug_assert!(rest.is_empty());
    // Accumulate in u64 (2^32 words of at most 2^32 - 1 cannot overflow
    // before 2^32 words: fold every 2^31 words to be safe).
    let mut acc = start as u64;
    for chunk in words.chunks(1 << 31) {
        for w in chunk {
            acc += u32::from_be_bytes(*w) as u64;
        }
        acc = fold(acc);
    }
    fold(acc) as u32
}

/// End-around carry: folds the bits above 32 back in.
fn fold(mut acc: u64) -> u64 {
    while acc >> 32 != 0 {
        acc = (acc & 0xFFFF_FFFF) + (acc >> 32);
    }
    acc
}

/// Ones' complement addition.
#[cfg(test)]
pub(crate) fn add(a: u32, b: u32) -> u32 {
    fold(a as u64 + b as u64) as u32
}

/// cfitsio's `ffesum`: the 16 characters whose bytes add `value` to a
/// string of sixteen `'0'`, avoiding ASCII punctuation, rotated by one byte
/// (the `CHECKSUM` value starts at column 12, 3 bytes into a word).
pub(crate) fn encode(value: u32) -> String {
    const EXCLUDE: [u8; 13] = [0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x5b, 0x5c, 0x5d, 0x5e, 0x5f, 0x60];
    let mut asc = [0u8; 16];
    for i in 0..4 {
        let byte = (value >> (24 - 8 * i)) & 0xff;
        let quotient = (byte / 4 + 0x30) as i32;
        let remainder = (byte % 4) as i32;
        let mut ch = [quotient; 4];
        ch[0] += remainder;
        loop {
            let mut changed = false;
            for ex in EXCLUDE {
                for j in [0, 2] {
                    if ch[j] as u8 == ex || ch[j + 1] as u8 == ex {
                        ch[j] += 1;
                        ch[j + 1] -= 1;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for j in 0..4 {
            asc[4 * j + i] = ch[j] as u8;
        }
    }
    (0..16).map(|i| asc[(i + 15) % 16] as char).collect()
}

/// Result of checking one HDU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Verified {
    /// `Some(true)` when `CHECKSUM` is present and the HDU sums to -0.
    pub(crate) checksum: Option<bool>,
    /// `Some(true)` when `DATASUM` is present and matches the data.
    pub(crate) datasum: Option<bool>,
}

/// Checks an HDU's `CHECKSUM` (over header and data blocks) and `DATASUM`
/// (over the data blocks).
pub(crate) fn verify(header_blocks: &[u8], data_blocks: &[u8], checksum: Option<&str>, datasum: Option<&str>) -> Verified {
    verify_with(header_blocks, sum32(data_blocks, 0), checksum, datasum)
}

/// [`verify`] with the data blocks' sum already computed (`dsum`).
pub(crate) fn verify_with(header_blocks: &[u8], dsum: u32, checksum: Option<&str>, datasum: Option<&str>) -> Verified {
    let datasum = datasum.map(|d| d.trim().parse::<u64>().ok() == Some(dsum as u64));
    let checksum = checksum.map(|_| {
        let total = sum32(header_blocks, dsum);
        // -0 in ones' complement; +0 only for an all-zero HDU, never valid.
        total == 0xFFFF_FFFF
    });
    Verified { checksum, datasum }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ones_complement_sum_wraps_the_carry() {
        assert_eq!(sum32(&[0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 2], 0), 2);
        assert_eq!(add(0xFFFF_FFFF, 1), 1);
        assert_eq!(sum32(&[], 7), 7);
    }

    #[test]
    fn encoding_cancels_the_sum() {
        // A header block holding the encoded complement of `s` in a
        // CHECKSUM card sums to -0 together with `s`.
        for s in [0u32, 1, 0x1234_5678, 0xFFFF_FFFE, 0x8000_0000, 0xDEAD_BEEF] {
            let mut block = vec![b' '; 2880];
            block[..10].copy_from_slice(b"CHECKSUM= ");
            block[10] = b'\'';
            block[11..27].copy_from_slice(b"0000000000000000");
            block[27] = b'\'';
            let base = sum32(&block, s);
            let code = encode(!base);
            assert!(code.bytes().all(|b| b.is_ascii_alphanumeric()), "{code}");
            block[11..27].copy_from_slice(code.as_bytes());
            assert_eq!(sum32(&block, s), 0xFFFF_FFFF, "{s:#x} {code}");
        }
    }
}
