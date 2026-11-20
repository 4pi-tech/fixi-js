//! Tile-compressed images (FITS Standard 4.0 §10): a `BINTABLE` with
//! `ZIMAGE = T`, one compressed tile per row.

mod dither;
mod hcompress;
mod plio;
mod rice;

use std::collections::BTreeMap;
use std::io::Read;

use flate2::read::{GzDecoder, ZlibDecoder};

use super::heap::Table;
use super::{native_ints, parse_header, resolve_blank, unsigned_convention, ParsedHdu};
use crate::document::Format;
use crate::error::{Error, Warning};
use crate::hdu::Compression;
use crate::header::{Header, Value};
use crate::image::{Image, OutputType, PixelData, PixelStats, ReadOptions};
use crate::region::{update_header, Selection};
use dither::{Dither, ZERO_VALUE};

#[cfg(test)]
thread_local! {
    /// Tiles decompressed on this thread (tests: partial reads must skip
    /// the others).
    pub(crate) static TILES_DECODED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Compression codec (`ZCMPTYPE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Codec {
    NoCompress,
    Gzip1,
    Gzip2,
    Rice1,
    Hcompress1,
    Plio1,
    Other(String),
}

impl Codec {
    fn parse(name: &str) -> Codec {
        match name.trim().to_ascii_uppercase().as_str() {
            "NOCOMPRESS" => Codec::NoCompress,
            "GZIP_1" => Codec::Gzip1,
            "GZIP_2" => Codec::Gzip2,
            "RICE_1" | "RICE_ONE" => Codec::Rice1,
            "HCOMPRESS_1" => Codec::Hcompress1,
            "PLIO_1" => Codec::Plio1,
            other => Codec::Other(other.to_string()),
        }
    }
}

/// `ZQUANTIZ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quantize {
    /// Integer image, or lossless float (`ZQUANTIZ = 'NONE'`).
    None,
    NoDither,
    Dither1,
    Dither2,
}

impl Quantize {
    fn name(self) -> Option<&'static str> {
        match self {
            Quantize::None => None,
            Quantize::NoDither => Some("NO_DITHER"),
            Quantize::Dither1 => Some("SUBTRACTIVE_DITHER_1"),
            Quantize::Dither2 => Some("SUBTRACTIVE_DITHER_2"),
        }
    }
}

/// Everything read from the compressed-image keywords.
#[derive(Debug, Clone)]
pub(crate) struct TiledInfo {
    pub(crate) codec: Codec,
    pub(crate) codec_name: String,
    pub(crate) zbitpix: i32,
    pub(crate) znaxis: Vec<usize>,
    pub(crate) ztile: Vec<usize>,
    pub(crate) quantize: Quantize,
    zdither0: i64,
    blocksize: usize,
    bytepix: usize,
    /// HCOMPRESS_1 `SMOOTH` parameter.
    smooth: bool,
}

impl TiledInfo {
    pub(crate) fn public(&self) -> Compression {
        Compression {
            codec: self.codec_name.clone(),
            tile: self.ztile.clone(),
            quantize: self.quantize.name().map(str::to_string),
        }
    }
}

fn int(header: &BTreeMap<String, Value>, key: &str) -> Option<i64> {
    header.get(key).and_then(Value::as_i64)
}

/// `Some` iff the HDU is a compressed image (`XTENSION = 'BINTABLE'`,
/// `ZIMAGE = T`); the inner result reports unusable compression keywords.
pub(crate) fn detect(index: usize, xtension: Option<&str>, header: &BTreeMap<String, Value>) -> Option<Result<TiledInfo, Error>> {
    if xtension != Some("BINTABLE") || header.get("ZIMAGE") != Some(&Value::Bool(true)) {
        return None;
    }
    Some(read_info(index, header))
}

fn read_info(hdu: usize, header: &BTreeMap<String, Value>) -> Result<TiledInfo, Error> {
    let missing = |key: &str| Error::MissingKeyword {
        hdu,
        key: key.to_string(),
    };
    let invalid = |key: &str, reason: String| Error::InvalidKeyword {
        hdu,
        key: key.to_string(),
        reason,
    };

    let codec_name = header
        .get("ZCMPTYPE")
        .map(Value::to_text)
        .ok_or_else(|| missing("ZCMPTYPE"))?
        .trim()
        .to_ascii_uppercase();
    let zbitpix = int(header, "ZBITPIX").ok_or_else(|| missing("ZBITPIX"))?;
    if ![8, 16, 32, 64, -32, -64].contains(&zbitpix) {
        return Err(invalid("ZBITPIX", format!("invalid value {}", zbitpix)));
    }
    let znaxis = int(header, "ZNAXIS").ok_or_else(|| missing("ZNAXIS"))?;
    if !(0..=999).contains(&znaxis) {
        return Err(invalid("ZNAXIS", format!("invalid value {}", znaxis)));
    }
    let mut axes = Vec::with_capacity(znaxis as usize);
    let mut tiles = Vec::with_capacity(znaxis as usize);
    for i in 1..=znaxis as usize {
        let key = format!("ZNAXIS{}", i);
        let n = int(header, &key).ok_or_else(|| missing(&key))?;
        let n = usize::try_from(n).map_err(|_| invalid(&key, format!("negative value {}", n)))?;
        axes.push(n);
        let key = format!("ZTILE{}", i);
        let default = if i == 1 { n } else { 1 };
        let t = match int(header, &key) {
            Some(t) if t >= 1 => t as usize,
            Some(t) => return Err(invalid(&key, format!("value {} is below 1", t))),
            None => default.max(1),
        };
        tiles.push(t);
    }

    let mut params: BTreeMap<String, i64> = BTreeMap::new();
    for i in 1..=99 {
        let name = match header.get(&format!("ZNAME{}", i)) {
            Some(v) => v.to_text().trim().to_ascii_uppercase(),
            None => break,
        };
        if let Some(v) = int(header, &format!("ZVAL{}", i)) {
            params.insert(name, v);
        }
    }

    let quantize = if zbitpix > 0 {
        Quantize::None
    } else {
        let has_zscale = header.contains_key("ZSCALE")
            || header
                .iter()
                .any(|(k, v)| k.starts_with("TTYPE") && v.to_text().trim().eq_ignore_ascii_case("ZSCALE"));
        match header.get("ZQUANTIZ").map(|v| v.to_text().trim().to_ascii_uppercase()) {
            // Older files: no ZQUANTIZ means NO_DITHER if the tiles carry a
            // scale, lossless floats otherwise.
            None if has_zscale => Quantize::NoDither,
            None => Quantize::None,
            Some(q) => match q.as_str() {
                "NO_DITHER" => Quantize::NoDither,
                "SUBTRACTIVE_DITHER_1" => Quantize::Dither1,
                "SUBTRACTIVE_DITHER_2" => Quantize::Dither2,
                "NONE" => Quantize::None,
                other => return Err(invalid("ZQUANTIZ", format!("unknown method '{}'", other))),
            },
        }
    };

    let positive = |key: &str, default: i64| -> Result<usize, Error> {
        let v = params.get(key).copied().unwrap_or(default);
        usize::try_from(v)
            .ok()
            .filter(|&v| v > 0)
            .ok_or_else(|| invalid(key, format!("invalid value {}", v)))
    };

    Ok(TiledInfo {
        codec: Codec::parse(&codec_name),
        codec_name,
        zbitpix: zbitpix as i32,
        znaxis: axes,
        ztile: tiles,
        quantize,
        zdither0: int(header, "ZDITHER0").unwrap_or(1),
        blocksize: positive("BLOCKSIZE", 32)?,
        bytepix: positive("BYTEPIX", 4)?,
        smooth: params.get("SMOOTH").copied().unwrap_or(0) != 0,
    })
}

// ------------------------------------------------------------- header

/// Keywords of the table header that describe the compression or the table
/// itself, and disappear from the image header.
fn is_compression_keyword(key: &str) -> bool {
    const EXACT: [&str; 22] = [
        "XTENSION", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2", "PCOUNT", "GCOUNT", "TFIELDS", "THEAP", "ZIMAGE",
        "ZCMPTYPE", "ZMASKCMP", "ZQUANTIZ", "ZDITHER0", "ZSCALE", "ZZERO", "ZBLANK", "ZSIMPLE", "ZTENSION",
        "ZBITPIX", "ZNAXIS", "ZPCOUNT",
    ];
    const PREFIXES: [&str; 13] = [
        "ZTILE", "ZNAME", "ZVAL", "ZNAXIS", "TTYPE", "TFORM", "TUNIT", "TDIM", "TNULL", "TSCAL", "TZERO", "TDISP",
        "ZGCOUNT",
    ];
    if EXACT.contains(&key) || key == "CHECKSUM" || key == "DATASUM" {
        return true;
    }
    PREFIXES.iter().any(|p| {
        key.strip_prefix(p)
            .map(|rest| rest.is_empty() || rest.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(false)
    })
}

fn card(key: &str, value: &str) -> String {
    format!("{:<8}= {:>20}", key, value)
}

/// Cards of the uncompressed image, from the cards of the table (FITS 4.0
/// §10.1.1, as cfitsio presents them).
/// Cards, flat keyword map and lines of a reconstructed image header.
pub(crate) type ImageHeader = (Vec<crate::header::Card>, BTreeMap<String, Value>, Vec<String>);

/// The image header of a compressed HDU: its cards, flat map and lines.
pub(crate) fn image_header(hdu: &ParsedHdu, info: &TiledInfo) -> Result<ImageHeader, Error> {
    let cards = image_cards(hdu, info);
    let padded: Vec<String> = cards.iter().map(|c| format!("{:<80}", c)).collect();
    let lines: Vec<&[u8]> = padded.iter().map(|c| c.as_bytes()).collect();
    // Warnings were already reported for the compressed header.
    let (records, values, _) = parse_header(&lines, hdu.index, false)?;
    Ok((records, values, cards))
}

pub(crate) fn image_cards(hdu: &ParsedHdu, info: &TiledInfo) -> Vec<String> {
    let header = &hdu.header;
    let mut out = Vec::with_capacity(hdu.cards.len());
    let primary = header.contains_key("ZSIMPLE");
    if primary {
        out.push(card("SIMPLE", "T"));
    } else {
        let xt = header
            .get("ZTENSION")
            .map(Value::to_text)
            .unwrap_or_else(|| "IMAGE".to_string());
        out.push(format!("{:<8}= '{:<8}'", "XTENSION", xt.trim()));
    }
    out.push(card("BITPIX", &info.zbitpix.to_string()));
    out.push(card("NAXIS", &info.znaxis.len().to_string()));
    for (i, n) in info.znaxis.iter().enumerate() {
        out.push(card(&format!("NAXIS{}", i + 1), &n.to_string()));
    }
    if !primary {
        out.push(card("PCOUNT", &int(header, "ZPCOUNT").unwrap_or(0).to_string()));
        out.push(card("GCOUNT", &int(header, "ZGCOUNT").unwrap_or(1).to_string()));
    }
    for c in &hdu.cards {
        let key = c.get(..8).unwrap_or(c).trim();
        let rest = c.get(8..).unwrap_or("");
        let renamed = match key {
            "ZEXTEND" => Some("EXTEND"),
            "ZBLOCKED" => Some("BLOCKED"),
            "ZHECKSUM" => Some("CHECKSUM"),
            "ZDATASUM" => Some("DATASUM"),
            _ => None,
        };
        match renamed {
            Some(new) => out.push(format!("{:<8}{}", new, rest)),
            None if is_compression_keyword(key) => {}
            None => out.push(c.clone()),
        }
    }
    out
}

// ------------------------------------------------------------- decode

/// Raw tile values before scaling.
enum Raw {
    Ints(Vec<i64>),
    Floats(Vec<f64>),
}

fn decompression(hdu: usize, codec: &str, reason: impl Into<String>) -> Error {
    Error::Decompression {
        hdu: Some(hdu),
        codec: codec.to_string(),
        reason: reason.into(),
    }
}

/// Inflates a gzip (or zlib) stream, reading at most `cap` bytes.
fn inflate(hdu: usize, codec: &str, bytes: &[u8], cap: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let limit = cap as u64 + 1;
    let result = if bytes.starts_with(&[0x1f, 0x8b]) {
        GzDecoder::new(bytes).take(limit).read_to_end(&mut out)
    } else {
        ZlibDecoder::new(bytes).take(limit).read_to_end(&mut out)
    };
    result.map_err(|e| decompression(hdu, codec, e.to_string()))?;
    if out.len() > cap {
        return Err(decompression(hdu, codec, format!("tile inflates past its {} bytes", cap)));
    }
    Ok(out)
}

/// Undoes GZIP_2 byte shuffling: all most-significant bytes first.
fn unshuffle(bytes: &[u8], size: usize) -> Vec<u8> {
    let n = bytes.len() / size;
    let mut out = vec![0u8; n * size];
    for (j, plane) in bytes.chunks_exact(n.max(1)).take(size).enumerate() {
        for (i, &b) in plane.iter().enumerate() {
            out[i * size + j] = b;
        }
    }
    out
}

/// Big-endian values of `size` bytes: floats or integers (1 byte unsigned).
fn from_be(bytes: &[u8], size: usize, float: bool) -> Option<Raw> {
    let chunks = bytes.chunks_exact(size);
    Some(match (size, float) {
        (4, true) => Raw::Floats(chunks.map(|c| f32::from_be_bytes(c.try_into().unwrap()) as f64).collect()),
        (8, true) => Raw::Floats(chunks.map(|c| f64::from_be_bytes(c.try_into().unwrap())).collect()),
        (1, false) => Raw::Ints(chunks.map(|c| c[0] as i64).collect()),
        (2, false) => Raw::Ints(chunks.map(|c| i16::from_be_bytes([c[0], c[1]]) as i64).collect()),
        (4, false) => Raw::Ints(chunks.map(|c| i32::from_be_bytes(c.try_into().unwrap()) as i64).collect()),
        (8, false) => Raw::Ints(chunks.map(|c| i64::from_be_bytes(c.try_into().unwrap())).collect()),
        _ => return None,
    })
}

impl Raw {
    fn len(&self) -> usize {
        match self {
            Raw::Ints(v) => v.len(),
            Raw::Floats(v) => v.len(),
        }
    }
}

struct Columns {
    compressed: usize,
    gzip: Option<usize>,
    uncompressed: Option<usize>,
    zscale: Option<usize>,
    zzero: Option<usize>,
    zblank: Option<usize>,
}

/// Output buffer of a tile-compressed image.
enum Sink {
    F32(Vec<f32>),
    F64(Vec<f64>),
    /// Stored integers, for [`OutputType::Native`] on an integer image.
    Raw(Vec<i64>),
}

pub(crate) fn decode(
    bytes: &[u8],
    hdu: &ParsedHdu,
    info: &TiledInfo,
    strict: bool,
    options: &ReadOptions,
) -> Result<Image, Error> {
    let index = hdu.index;
    let codec_name = info.codec_name.as_str();
    if let Codec::Other(_) = &info.codec {
        return Err(Error::Unsupported {
            hdu: Some(index),
            what: format!("{} tile compression", codec_name),
        });
    }
    if info.znaxis.is_empty() {
        return Err(Error::NotAnImage { hdu: index });
    }

    let data = &bytes[hdu.data_offset..hdu.data_offset + hdu.data_length];
    let table = Table::new(index, &hdu.header, data)?;
    let columns = Columns {
        compressed: table.column("COMPRESSED_DATA").ok_or_else(|| Error::Fits {
            hdu: index,
            reason: "compressed image without a COMPRESSED_DATA column".to_string(),
        })?,
        gzip: table.column("GZIP_COMPRESSED_DATA"),
        uncompressed: table.column("UNCOMPRESSED_DATA"),
        zscale: table.column("ZSCALE"),
        zzero: table.column("ZZERO"),
        zblank: table.column("ZBLANK"),
    };

    // Tile grid, axis 1 fastest.
    let ndim = info.znaxis.len();
    let per_axis: Vec<usize> = info.znaxis.iter().zip(&info.ztile).map(|(n, t)| n.div_ceil(*t)).collect();
    let overflow = |what: &str| Error::Fits {
        hdu: index,
        reason: format!("{} overflow", what),
    };
    let tile_count = per_axis
        .iter()
        .try_fold(1usize, |a, &n| a.checked_mul(n))
        .ok_or_else(|| overflow("tile count"))?;
    if table.rows < tile_count {
        return Err(Error::Fits {
            hdu: index,
            reason: format!("table has {} rows for {} tiles", table.rows, tile_count),
        });
    }
    let pixel_count = info
        .znaxis
        .iter()
        .try_fold(1usize, |a, &n| a.checked_mul(n))
        .ok_or_else(|| overflow("pixel count"))?;
    // No codec here inflates more than ~1000:1; refuse to allocate for an
    // image the compressed data cannot possibly hold.
    let budget = (data.len() + 2880).saturating_mul(2048);
    if pixel_count > budget {
        return Err(Error::Fits {
            hdu: index,
            reason: format!("{} pixels declared, more than {} bytes of tiles can hold", pixel_count, data.len()),
        });
    }

    // Reconstructed header and its BLANK, for integer images.
    let (records, values, cards) = image_header(hdu, info)?;
    let mut warnings: Vec<Warning> = Vec::new();
    let blank = resolve_blank(index, &values, info.zbitpix, strict, &mut warnings)?;
    let bzero = values.get("BZERO").and_then(Value::as_f64).unwrap_or(0.0);
    let bscale = values.get("BSCALE").and_then(Value::as_f64).unwrap_or(1.0);
    let kw_zscale = hdu.header.get("ZSCALE").and_then(Value::as_f64);
    let kw_zzero = hdu.header.get("ZZERO").and_then(Value::as_f64);
    let kw_zblank = int(&hdu.header, "ZBLANK");

    // Region / stride (spec 7): only the tiles that hold a selected pixel
    // are decompressed, and only selected pixels are scattered and counted.
    let selection = Selection::resolve(index, &info.znaxis, options.region.as_ref(), options.stride.as_deref())?;
    let out_len = selection.len();

    // Native on a float image returns its physical floats in ZBITPIX's type
    // (the stored quantized integers mean nothing on their own).
    let output = options.output;
    let native_raw = output == OutputType::Native && info.zbitpix > 0;
    if native_raw && columns.zblank.is_some() {
        return Err(Error::Unsupported {
            hdu: Some(index),
            what: "native output with a per-tile ZBLANK column".to_string(),
        });
    }
    let wide = output == OutputType::F64 || (output == OutputType::Native && info.zbitpix == -64);
    fn alloc<T: Clone>(n: usize, zero: T) -> Option<Vec<T>> {
        let mut v = Vec::new();
        v.try_reserve_exact(n).ok()?;
        v.resize(n, zero);
        Some(v)
    }
    let mut image = if native_raw {
        alloc(out_len, 0i64).map(Sink::Raw)
    } else if wide {
        alloc(out_len, 0f64).map(Sink::F64)
    } else {
        alloc(out_len, 0f32).map(Sink::F32)
    }
    .ok_or_else(|| overflow("image allocation"))?;
    // cfitsio rounds unquantized values through f32 for 32-bit images when
    // it returns floats; f64 output keeps the full value, as when cfitsio is
    // asked for doubles.
    let round32 = info.zbitpix == -32 && !wide;
    let native_null = kw_zblank.or(blank);
    let mut stats = PixelStats::new();
    let mut blank_count = 0usize;

    // A full read counts statistics while decoding each tile and copies
    // whole rows (as before spec 7); a partial read flags BLANK pixels and
    // counts at scatter time, over the selected pixels only.
    let full = selection.is_full();
    let mut values_buf: Vec<f64> = Vec::new();
    let mut blank_buf: Vec<bool> = Vec::new();
    let mut raw_buf: Vec<i64> = Vec::new();
    // Selected pixels of a tile along each axis: an arithmetic progression,
    // (first index in the tile, first index in the output, count); the
    // tile index then steps by `selection.step[d]`, the output index by 1.
    let mut picks: Vec<(usize, usize, usize)> = vec![(0, 0, 0); ndim];
    for t in 0..tile_count {
        // Tile origin and size.
        let mut rem = t;
        let mut start = vec![0usize; ndim];
        let mut size = vec![0usize; ndim];
        for d in 0..ndim {
            let c = rem % per_axis[d];
            rem /= per_axis[d];
            start[d] = c * info.ztile[d];
            size[d] = info.ztile[d].min(info.znaxis[d] - start[d]);
        }
        let tile_pixels: usize = size.iter().product();

        for d in 0..ndim {
            let (s0, step, count) = (selection.start[d], selection.step[d], selection.count[d]);
            let first = start[d].max(s0).saturating_sub(s0).div_ceil(step);
            // Last selected index below the tile's end, exclusive.
            let end = (start[d] + size[d]).saturating_sub(s0).div_ceil(step).min(count);
            let n = end.saturating_sub(first);
            picks[d] = if n == 0 { (0, 0, 0) } else { (s0 + first * step - start[d], first, n) };
        }
        if picks.iter().any(|p| p.2 == 0) {
            continue;
        }
        #[cfg(test)]
        TILES_DECODED.with(|c| c.set(c.get() + 1));

        let raw = tile_raw(&table, &columns, info, t, &size)?;
        if raw.len() != tile_pixels {
            return Err(decompression(
                index,
                codec_name,
                format!("tile {} holds {} pixels, expected {}", t + 1, raw.len(), tile_pixels),
            ));
        }

        // Physical values of the tile (or, for native integers, the stored
        // ones).
        values_buf.clear();
        blank_buf.clear();
        raw_buf.clear();
        match raw {
            Raw::Ints(v) if native_raw => raw_buf.extend(v),
            Raw::Floats(v) if full => values_buf.extend(v.into_iter().map(|f| stats.record64(bzero + bscale * f))),
            Raw::Floats(v) => {
                values_buf.extend(v.into_iter().map(|f| bzero + bscale * f));
                blank_buf.resize(values_buf.len(), false);
            }
            Raw::Ints(v) if info.zbitpix > 0 => {
                let null = match columns.zblank {
                    Some(c) => Some(table.integer(t, c)?),
                    None => kw_zblank.or(blank),
                };
                if full {
                    for i in v {
                        if Some(i) == null {
                            blank_count += 1;
                            stats.nan_count += 1;
                            values_buf.push(f64::NAN);
                        } else {
                            values_buf.push(stats.record64(bzero + bscale * i as f64));
                        }
                    }
                } else {
                    for i in v {
                        let is_null = Some(i) == null;
                        blank_buf.push(is_null);
                        values_buf.push(if is_null { f64::NAN } else { bzero + bscale * i as f64 });
                    }
                }
            }
            Raw::Ints(v) => {
                let scale = match columns.zscale {
                    Some(c) => table.scalar(t, c)?,
                    None => kw_zscale.ok_or_else(|| Error::MissingKeyword {
                        hdu: index,
                        key: "ZSCALE".to_string(),
                    })?,
                };
                let zero = match columns.zzero {
                    Some(c) => table.scalar(t, c)?,
                    None => kw_zzero.unwrap_or(0.0),
                };
                let null = match columns.zblank {
                    Some(c) => Some(table.integer(t, c)?),
                    None => kw_zblank,
                };
                let mut dither = match info.quantize {
                    Quantize::Dither1 | Quantize::Dither2 => Some(Dither::new(t + 1, info.zdither0)),
                    _ => None,
                };
                let zero_code = info.quantize == Quantize::Dither2;
                for i in v {
                    let r = dither.as_mut().map(Dither::next);
                    if Some(i) == null {
                        if full {
                            blank_count += 1;
                            stats.nan_count += 1;
                        } else {
                            blank_buf.push(true);
                        }
                        values_buf.push(f64::NAN);
                        continue;
                    }
                    let f = if zero_code && i == ZERO_VALUE {
                        0.0
                    } else {
                        // Fused multiply-add: ZZERO can be ~1e10 and cancel
                        // the product almost entirely, so one rounding
                        // instead of two matters. Same result on every
                        // platform (in software where there is no FMA).
                        match r {
                            Some(r) => (i as f64 - r + 0.5).mul_add(scale, zero),
                            None => (i as f64).mul_add(scale, zero),
                        }
                    };
                    // Rounded through f32 for 32-bit images, as cfitsio does.
                    let f = if round32 { f as f32 as f64 } else { f };
                    if full {
                        values_buf.push(stats.record64(bzero + bscale * f));
                    } else {
                        blank_buf.push(false);
                        values_buf.push(bzero + bscale * f);
                    }
                }
            }
        }

        // Scatter the selected pixels; statistics over those only.
        let mut odometer = vec![0usize; ndim];
        loop {
            let (mut tile_base, mut out_base) = (0usize, 0usize);
            let (mut tile_stride, mut out_stride) = (size[0], selection.count[0]);
            for d in 1..ndim {
                let (local0, out0, _) = picks[d];
                tile_base += (local0 + odometer[d] * selection.step[d]) * tile_stride;
                out_base += (out0 + odometer[d]) * out_stride;
                tile_stride *= size[d];
                out_stride *= selection.count[d];
            }
            // One output type per image: matched once per row, not per pixel.
            let (local0, out0, len) = picks[0];
            let row = Row {
                tile: tile_base + local0,
                out: out_base + out0,
                len,
                step: selection.step[0],
            };
            match &mut image {
                Sink::Raw(dst) => {
                    for k in 0..len {
                        dst[row.out + k] = raw_buf[row.tile + k * row.step];
                    }
                }
                // Full read: statistics already counted, rows copied whole.
                Sink::F32(dst) if full => dst[row.out..row.out + len]
                    .iter_mut()
                    .zip(&values_buf[row.tile..row.tile + len])
                    .for_each(|(o, &v)| *o = v as f32),
                Sink::F64(dst) if full => {
                    dst[row.out..row.out + len].copy_from_slice(&values_buf[row.tile..row.tile + len])
                }
                Sink::F32(dst) => scatter_row(dst, row, (&values_buf, &blank_buf), (&mut stats, &mut blank_count), |v| v as f32),
                Sink::F64(dst) => scatter_row(dst, row, (&values_buf, &blank_buf), (&mut stats, &mut blank_count), |v| v),
            }
            let mut d = 1;
            while d < ndim {
                odometer[d] += 1;
                if odometer[d] < picks[d].2 {
                    break;
                }
                odometer[d] = 0;
                d += 1;
            }
            if d >= ndim {
                break;
            }
        }
    }
    let (mut min, mut max) = stats.bounds(out_len);
    let mut scaling = None;
    let mut nan_count = stats.nan_count;
    let data = match image {
        Sink::F32(v) => PixelData::F32(v),
        Sink::F64(v) => PixelData::F64(v),
        Sink::Raw(v) => {
            let unsigned = unsigned_convention(info.zbitpix, bzero, bscale, &cards);
            let (data, s, sc) = native_ints(v.into_iter(), info.zbitpix, out_len, native_null, bzero, bscale, unsigned);
            (min, max, nan_count, blank_count) = s;
            scaling = sc;
            data
        }
    };

    let mut header = Header::from_cards(records, cards);
    match output {
        OutputType::F32 => {
            header.insert("FIXI_ORIG_BITPIX", Value::Int(info.zbitpix as i64));
            header.insert("BITPIX", Value::Int(-32));
        }
        OutputType::F64 => {
            header.insert("FIXI_ORIG_BITPIX", Value::Int(info.zbitpix as i64));
            header.insert("BITPIX", Value::Int(-64));
            for key in ["BZERO", "BSCALE", "BLANK"] {
                header.remove(key);
            }
        }
        OutputType::Native => {}
    }
    update_header(&mut header, &selection);

    let shape = selection.out_shape();

    Ok(Image {
        index,
        extname: hdu.extname.clone(),
        format: Format::Fits,
        naxis: info.znaxis.len(),
        shape,
        output,
        data,
        scaling,
        min,
        max,
        blank_count,
        nan_count,
        header,
        properties: BTreeMap::new(),
        warnings,
        compression: Some(info.public()),
        compressed_header: Some(hdu.full_header()),
        cfa: None,
    })
}

/// A row of selected pixels: `len` of them, from `tile` every `step` in the
/// tile buffer, to `out` onwards in the output.
#[derive(Clone, Copy)]
struct Row {
    tile: usize,
    out: usize,
    len: usize,
    step: usize,
}

/// Writes one row of selected tile pixels into the output, counting BLANK
/// pixels and recording statistics over those pixels only.
#[inline(always)]
fn scatter_row<E: Copy>(
    dst: &mut [E],
    row: Row,
    (values, blanks): (&[f64], &[bool]),
    (stats, blank_count): (&mut PixelStats, &mut usize),
    convert: impl Fn(f64) -> E,
) {
    for (k, slot) in dst[row.out..row.out + row.len].iter_mut().enumerate() {
        let ti = row.tile + k * row.step;
        let v = if blanks[ti] {
            *blank_count += 1;
            stats.nan_count += 1;
            f64::NAN
        } else {
            stats.record64(values[ti])
        };
        *slot = convert(v);
    }
}

/// Raw values of tile `t` (0-based), from whichever column holds it.
fn tile_raw(table: &Table, columns: &Columns, info: &TiledInfo, t: usize, size: &[usize]) -> Result<Raw, Error> {
    let tile_pixels: usize = size.iter().product();
    let hdu = table.hdu;
    let codec = info.codec_name.as_str();
    let float_image = info.zbitpix < 0;
    let native = (info.zbitpix.unsigned_abs() / 8) as usize;
    let cap = tile_pixels.saturating_mul(8);

    let (data, element) = table.array(t, columns.compressed)?;
    if !data.is_empty() {
        // Quantized floats are stored as 4-byte integers; lossless floats
        // (ZQUANTIZ = 'NONE') as the floats themselves.
        let lossless_float = float_image && info.quantize == Quantize::None;
        let as_values = |bytes: &[u8]| -> Result<Raw, Error> {
            let size = bytes.len().checked_div(tile_pixels).unwrap_or(native);
            if size * tile_pixels != bytes.len() {
                return Err(decompression(hdu, codec, format!("tile {} has {} bytes for {} pixels", t + 1, bytes.len(), tile_pixels)));
            }
            from_be(bytes, size, lossless_float)
                .ok_or_else(|| decompression(hdu, codec, format!("tile {}: {}-byte pixels", t + 1, size)))
        };
        return match info.codec {
            Codec::NoCompress => as_values(data),
            Codec::Gzip1 => as_values(&inflate(hdu, codec, data, cap)?),
            Codec::Gzip2 => {
                let inflated = inflate(hdu, codec, data, cap)?;
                let size = inflated.len().checked_div(tile_pixels).unwrap_or(1);
                if size == 0 {
                    return Err(decompression(hdu, codec, format!("tile {} is too short", t + 1)));
                }
                as_values(&unshuffle(&inflated, size))
            }
            Codec::Rice1 => {
                if lossless_float {
                    return Err(decompression(hdu, codec, "RICE_1 cannot hold unquantized floats"));
                }
                rice::decode(data, info.bytepix, tile_pixels, info.blocksize)
                    .map(Raw::Ints)
                    .map_err(|reason| decompression(hdu, codec, format!("tile {}: {}", t + 1, reason)))
            }
            Codec::Hcompress1 => {
                if lossless_float {
                    return Err(decompression(hdu, codec, "HCOMPRESS_1 cannot hold unquantized floats"));
                }
                // 2-D tiles: axis 1 is the fast one; any further axes of
                // length > 1 are not representable.
                let fast = size.first().copied().unwrap_or(1);
                let slow = size.get(1).copied().unwrap_or(1);
                if fast * slow != tile_pixels {
                    return Err(decompression(hdu, codec, format!("tile {} is not 2-D: {:?}", t + 1, size)));
                }
                let narrow = info.zbitpix == 8 || info.zbitpix == 16;
                hcompress::decode(data, (slow, fast), info.smooth, narrow)
                    .map(Raw::Ints)
                    .map_err(|reason| decompression(hdu, codec, format!("tile {}: {}", t + 1, reason)))
            }
            Codec::Plio1 => {
                // The line list is 16-bit words (cfitsio reads it as TSHORT).
                let words: Vec<i16> = match element {
                    b'I' => data.chunks_exact(2).map(|c| i16::from_be_bytes([c[0], c[1]])).collect(),
                    b'B' => data.iter().map(|&b| b as i16).collect(),
                    other => {
                        return Err(decompression(
                            hdu,
                            codec,
                            format!("COMPRESSED_DATA of type '{}' cannot hold a line list", other as char),
                        ))
                    }
                };
                plio::decode(&words, tile_pixels)
                    .map(Raw::Ints)
                    .map_err(|reason| decompression(hdu, codec, format!("tile {}: {}", t + 1, reason)))
            }
            Codec::Other(_) => Err(Error::Unsupported {
                hdu: Some(hdu),
                what: format!("{} tile compression", codec),
            }),
        };
    }

    // Tiles that could not be compressed with the main codec: stored
    // losslessly with gzip, or raw.
    if let Some(col) = columns.gzip {
        let (gz, _) = table.array(t, col)?;
        if !gz.is_empty() {
            let inflated = inflate(hdu, "GZIP_COMPRESSED_DATA", gz, cap)?;
            return from_be(&inflated, native, float_image).ok_or_else(|| {
                decompression(hdu, "GZIP_COMPRESSED_DATA", format!("tile {}: bad pixel size", t + 1))
            });
        }
    }
    if let Some(col) = columns.uncompressed {
        let (raw, element) = table.array(t, col)?;
        if !raw.is_empty() {
            let (size, float) = match element {
                b'B' => (1, false),
                b'I' => (2, false),
                b'J' => (4, false),
                b'K' => (8, false),
                b'E' => (4, true),
                b'D' => (8, true),
                _ => (0, false),
            };
            return from_be(raw, size, float)
                .ok_or_else(|| decompression(hdu, "UNCOMPRESSED_DATA", format!("unsupported element type in tile {}", t + 1)));
        }
    }
    Err(decompression(hdu, codec, format!("tile {} has no data", t + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip2_unshuffle() {
        // Three 2-byte pixels 0x0102, 0x0304, 0x0506 shuffled: MSBs first.
        let shuffled = [0x01, 0x03, 0x05, 0x02, 0x04, 0x06];
        assert_eq!(unshuffle(&shuffled, 2), vec![1, 2, 3, 4, 5, 6]);
        let shuffled = [1, 5, 2, 6, 3, 7, 4, 8];
        assert_eq!(unshuffle(&shuffled, 4), vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(unshuffle(&[9, 8, 7], 1), vec![9, 8, 7]);
    }

    #[test]
    fn compression_keywords_are_recognised() {
        for key in ["ZTILE1", "ZNAME12", "TFORM3", "ZNAXIS2", "TTYPE1", "CHECKSUM", "ZIMAGE", "ZQUANTIZ"] {
            assert!(is_compression_keyword(key), "{key}");
        }
        for key in ["BZERO", "BLANK", "OBJECT", "ZTILES", "TFORMAT", "EXTNAME", "ZEXTEND", "HISTORY"] {
            assert!(!is_compression_keyword(key), "{key}");
        }
    }
}
