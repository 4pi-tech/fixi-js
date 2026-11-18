//! PLIO decoder for the `PLIO_1` tiled-image codec: IRAF pixel lists.
//!
//! Translated from `pl_l2pi` in cfitsio's `pliocomp.c` (D. Tody, NRAO,
//! itself an f2c translation of IRAF's SPP code; see README.md
//! "Third-party code").
//!
//! A line list is a header followed by 16-bit instructions: a 4-bit opcode
//! and 12 bits of data. Opcodes: 0 a run of zeros, 1 set the current value
//! (data + next word << 12), 2 / 3 add / subtract data, 4 a run of the
//! current value, 5 a run of zeros ending with one current-value pixel,
//! 6 / 7 add / subtract data then emit one pixel.

/// Decodes `npix` pixels from the line list `ll` (16-bit words).
pub(crate) fn decode(ll: &[i16], npix: usize) -> Result<Vec<i64>, String> {
    let word = |i: usize| -> Result<i32, String> {
        // `i` is 1-based, as in the original.
        ll.get(i.wrapping_sub(1))
            .map(|&w| w as i32)
            .ok_or_else(|| format!("line list ends at word {}", ll.len()))
    };
    let (lllen, first) = if word(3)? > 0 {
        (word(3)?, 4)
    } else {
        ((word(5)? << 15) + word(4)?, word(2)? + 1)
    };
    let mut out = vec![0i64; npix];
    if npix == 0 || lllen <= 0 {
        return Ok(out);
    }
    if first < 1 {
        return Err(format!("invalid first instruction index {}", first));
    }
    let (xs, xe) = (1i64, npix as i64);
    let mut op = 1usize; // next output pixel, 1-based
    let mut x1 = 1i64;
    let mut pv = 1i64;
    let mut ip = first as usize;
    while ip <= lllen as usize {
        let w = word(ip)?;
        let opcode = w / 4096;
        let data = (w & 4095) as i64;
        match opcode {
            0 | 4 | 5 => {
                let x2 = x1 + data - 1;
                let i1 = x1.max(xs);
                let i2 = x2.min(xe);
                let np = i2 - i1 + 1;
                if np > 0 {
                    let otop = op + np as usize - 1;
                    let fill = if opcode == 4 { pv } else { 0 };
                    out[op - 1..otop].iter_mut().for_each(|v| *v = fill);
                    if opcode == 5 && i2 == x2 {
                        out[otop - 1] = pv;
                    }
                    op = otop + 1;
                }
                x1 = x2 + 1;
            }
            1 => {
                pv = ((word(ip + 1)? as i64) << 12) + data;
                ip += 1; // skip the high word
            }
            2 => pv += data,
            3 => pv -= data,
            6 | 7 => {
                pv += if opcode == 6 { data } else { -data };
                if x1 >= xs && x1 <= xe {
                    out[op - 1] = pv;
                    op += 1;
                }
                x1 += 1;
            }
            _ => {}
        }
        if x1 > xe {
            break;
        }
        ip += 1;
    }
    // Remaining pixels stay zero.
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Header in the current format: word 2 = header length (7), word 3 =
    /// -100, words 4-5 = list length.
    fn list(body: &[i16]) -> Vec<i16> {
        let len = 7 + body.len() as i16;
        let mut ll = vec![0, 7, -100, len, 0, 0, 0];
        ll.extend_from_slice(body);
        ll
    }

    #[test]
    fn runs_and_single_pixels() {
        // 3 zeros, value 5 for 2 pixels, one pixel of 7, zeros to the end.
        let body = [
            3,           // opcode 0: 3 zeros
            2 << 12 | 4, // opcode 2: pv = 1 + 4 = 5
            4 << 12 | 2, // opcode 4: 2 pixels of 5
            6 << 12 | 2, // opcode 6: pv = 7, emit one pixel
        ];
        assert_eq!(
            decode(&list(&body), 9).unwrap(),
            vec![0, 0, 0, 5, 5, 7, 0, 0, 0]
        );
    }

    #[test]
    fn set_value_and_zero_run_ending_in_a_pixel() {
        let body = [
            1 << 12 | 3,
            1,            // opcode 1: pv = 3 + (1 << 12) = 4099
            5 << 12 | 3,  // opcode 5: 2 zeros then one 4099
            7 << 12 | 99, // opcode 7: pv = 4000, emit
        ];
        assert_eq!(decode(&list(&body), 4).unwrap(), vec![0, 0, 4099, 4000]);
    }

    #[test]
    fn truncated_lists_are_errors() {
        let ll = list(&[1 << 12 | 3]); // opcode 1 needs a second word
        assert!(decode(&ll, 4).is_err());
        assert!(decode(&[0, 7], 4).is_err());
    }
}
