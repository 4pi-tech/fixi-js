use std::io::Read;

use flate2::read::ZlibDecoder;
use ruzstd::StreamingDecoder as ZstdDecoder;

pub(crate) fn decode_zlib(input: &[u8], expected_size: usize) -> Result<Vec<u8>, String> {
    let mut decoder = ZlibDecoder::new(input);
    let mut out = Vec::with_capacity(expected_size);
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib decode failed: {}", e))?;
    if expected_size != 0 && out.len() != expected_size {
        return Err(format!(
            "zlib decoded size mismatch: expected {}, got {}",
            expected_size,
            out.len()
        ));
    }
    Ok(out)
}

pub(crate) fn decode_lz4(input: &[u8], expected_size: usize) -> Result<Vec<u8>, String> {
    if expected_size == 0 {
        return Err("lz4 raw block requires a non-zero uncompressed size".to_string());
    }
    lz4_flex::block::decompress(input, expected_size)
        .map_err(|e| format!("lz4 decode failed: {}", e))
}

pub(crate) fn decode_zstd(input: &[u8], expected_size: usize) -> Result<Vec<u8>, String> {
    let mut decoder = ZstdDecoder::new(input).map_err(|e| format!("zstd init failed: {}", e))?;
    let mut out = Vec::with_capacity(expected_size);
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("zstd decode failed: {}", e))?;
    if expected_size != 0 && out.len() != expected_size {
        return Err(format!(
            "zstd decoded size mismatch: expected {}, got {}",
            expected_size,
            out.len()
        ));
    }
    Ok(out)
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
        assert!(err.contains("mismatch"));
    }
}
