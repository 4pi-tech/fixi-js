//! Block decompression for XISF data blocks.

use std::io::Read;

use flate2::read::ZlibDecoder;
use ruzstd::StreamingDecoder as ZstdDecoder;

use crate::error::Error;

fn failed(codec: &str, reason: impl Into<String>) -> Error {
    Error::Decompression {
        hdu: None,
        codec: codec.to_string(),
        reason: reason.into(),
    }
}

fn check_size(codec: &str, expected: usize, got: usize) -> Result<(), Error> {
    if expected != 0 && got != expected {
        return Err(failed(
            codec,
            format!("decoded size mismatch: expected {}, got {}", expected, got),
        ));
    }
    Ok(())
}

/// Reads at most `expected + 1` bytes so a hostile stream cannot inflate
/// without bound; the size check then rejects it.
fn read_capped(reader: impl Read, codec: &str, expected: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(expected);
    let limit = if expected == 0 { u64::MAX } else { expected as u64 + 1 };
    reader
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|e| failed(codec, e.to_string()))?;
    check_size(codec, expected, out.len())?;
    Ok(out)
}

pub(crate) fn decode_zlib(input: &[u8], expected_size: usize) -> Result<Vec<u8>, Error> {
    read_capped(ZlibDecoder::new(input), "zlib", expected_size)
}

pub(crate) fn decode_lz4(input: &[u8], expected_size: usize) -> Result<Vec<u8>, Error> {
    if expected_size == 0 {
        return Err(failed("lz4", "raw block requires a non-zero uncompressed size"));
    }
    lz4_flex::block::decompress(input, expected_size).map_err(|e| failed("lz4", e.to_string()))
}

pub(crate) fn decode_zstd(input: &[u8], expected_size: usize) -> Result<Vec<u8>, Error> {
    let decoder = ZstdDecoder::new(input).map_err(|e| failed("zstd", e.to_string()))?;
    read_capped(decoder, "zstd", expected_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    fn sample() -> Vec<u8> {
        (0u8..=255u8).cycle().take(4096).collect()
    }

    #[test]
    fn roundtrip_zlib() {
        let original = sample();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&original).unwrap();
        let compressed = encoder.finish().unwrap();
        let decoded = decode_zlib(&compressed, original.len()).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn roundtrip_lz4() {
        let original = sample();
        let compressed = lz4_flex::block::compress(&original);
        let decoded = decode_lz4(&compressed, original.len()).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn zlib_size_mismatch_rejected() {
        let original = sample();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&original).unwrap();
        let compressed = encoder.finish().unwrap();
        let err = decode_zlib(&compressed, original.len() + 1).unwrap_err();
        assert!(err.to_string().contains("mismatch"), "{err}");
    }
}
