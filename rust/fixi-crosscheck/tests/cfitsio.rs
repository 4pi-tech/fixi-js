//! fixi against cfitsio (through the `fitsio` crate) on every FITS fixture:
//! HDU count, kinds, shapes, BITPIX, and every pixel of every image HDU,
//! NaN mask included. Needs libcfitsio: `cargo test -p fixi-crosscheck`.

use std::io::Read;
use std::path::{Path, PathBuf};

use fitsio::hdu::HduInfo;
use fitsio::FitsFile;
use fixi::{Compliance, Document, HduKind, OutputType, ParseOptions, PixelData, ReadOptions};

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data")
}

/// Every FITS fixture cfitsio can open directly (it inflates .gz itself).
/// bzip2 is skipped: cfitsio has no bzip2 reader.
fn fixtures() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in ["fits", "compressed", "compressed/tiles", "compressed/tiles/src"] {
        for entry in std::fs::read_dir(data_dir().join(dir)).expect("fixture dir") {
            let path = entry.expect("entry").path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.ends_with(".fits") || name.ends_with(".fts") || name.ends_with(".fits.gz") || name.ends_with(".fz") {
                out.push(path);
            }
        }
    }
    out.sort();
    assert!(out.len() >= 25, "fixtures missing: {out:?}");
    out
}

fn fixi_bytes(path: &Path) -> Vec<u8> {
    let raw = std::fs::read(path).expect("read fixture");
    if path.extension().and_then(|e| e.to_str()) == Some("gz") {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..])
            .read_to_end(&mut out)
            .expect("gunzip");
        out
    } else {
        raw
    }
}

/// BITPIX of HDU `index` as cfitsio presents it (ZBITPIX for a compressed
/// image).
fn cfitsio_bitpix(file: &mut FitsFile, index: usize) -> i32 {
    let (mut status, mut hdutype, mut bitpix) = (0, 0, 0);
    // SAFETY: test-only FFI into cfitsio.
    unsafe {
        let raw = file.as_raw();
        fitsio::sys::ffmahd(raw, index as i32 + 1, &mut hdutype, &mut status);
        fitsio::sys::ffgidt(raw, &mut bitpix, &mut status);
    }
    assert_eq!(status, 0, "cfitsio BITPIX of HDU {index}: status {status}");
    bitpix
}

/// Physical pixels of HDU `index` (0-based) as cfitsio reads them, with
/// undefined (BLANK) pixels as NaN.
fn cfitsio_pixels(file: &mut FitsFile, index: usize, count: usize) -> Vec<f64> {
    let mut out = vec![0f64; count];
    let mut status = 0;
    let mut hdutype = 0;
    let mut anynul = 0;
    // SAFETY: test-only FFI into cfitsio with a buffer of `count` doubles.
    unsafe {
        let raw = file.as_raw();
        fitsio::sys::ffmahd(raw, index as i32 + 1, &mut hdutype, &mut status);
        fitsio::sys::ffgpvd(
            raw,
            1,
            1,
            count as i64,
            f64::NAN,
            out.as_mut_ptr(),
            &mut anynul,
            &mut status,
        );
    }
    assert_eq!(
        status, 0,
        "cfitsio read of HDU {index} failed with status {status}"
    );
    out
}

#[test]
fn every_fixture_matches_cfitsio() {
    let mut images = 0;
    let mut natives = 0;
    for path in fixtures() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let doc = Document::from_bytes(fixi_bytes(&path), &ParseOptions::new(Compliance::Compat))
            .unwrap_or_else(|e| panic!("{name}: fixi: {e}"));
        let mut file = FitsFile::open(&path).unwrap_or_else(|e| panic!("{name}: cfitsio: {e}"));
        let count = file.iter().count();
        assert_eq!(doc.hdus().len(), count, "{name}: HDU count");

        for hdu in doc.hdus() {
            let at = format!("{name} HDU {}", hdu.index);
            let theirs = file.hdu(hdu.index).unwrap_or_else(|e| panic!("{at}: {e}"));
            match (&theirs.info, hdu.kind) {
                (HduInfo::ImageInfo { shape, .. }, HduKind::Image | HduKind::CompressedImage) => {
                    let bitpix = cfitsio_bitpix(&mut file, hdu.index);
                    assert_eq!(hdu.bitpix, Some(bitpix), "{at}: BITPIX");
                    // fitsio reports the shape slowest axis first.
                    let mut reversed = shape.clone();
                    reversed.reverse();
                    assert_eq!(reversed, hdu.shape, "{at}: shape");
                }
                (HduInfo::ImageInfo { shape, .. }, HduKind::Other) => {
                    assert!(
                        shape.iter().product::<usize>() == 0 || shape.is_empty(),
                        "{at}: data-less image"
                    );
                    continue;
                }
                (HduInfo::TableInfo { .. }, HduKind::BinTable | HduKind::AsciiTable) => continue,
                (info, kind) => panic!("{at}: cfitsio says {info:?}, fixi says {kind:?}"),
            }

            let codec = hdu.compression.as_ref().map(|c| c.codec.as_str());
            let image = doc
                .read_image(hdu.index, &ReadOptions::default())
                .unwrap_or_else(|e| panic!("{at}: {e}"));
            let mut reference = cfitsio_pixels(&mut file, hdu.index, image.data.len());
            if codec == Some("NOCOMPRESS") {
                // cfitsio 4.6 returns NOCOMPRESS tiles (UNCOMPRESSED_DATA)
                // without BZERO / BSCALE, although funpack restores the
                // scaled image byte for byte. Scale its output here.
                let get = |k: &str| image.header.get(k).and_then(fixi::Value::as_f64);
                let (bzero, bscale) = (get("BZERO").unwrap_or(0.0), get("BSCALE").unwrap_or(1.0));
                reference.iter_mut().for_each(|v| *v = bzero + bscale * *v);
            }
            // Both scale in f64 (BZERO + BSCALE * stored), fixi then rounds
            // to f32: the results must be bit-identical. One exception, for
            // quantized floats: `(i - r + 0.5) * ZSCALE + ZZERO` cancels
            // catastrophically when fpack shifts ZZERO far from zero (it does
            // when the image has nulls). fixi uses a fused multiply-add (one
            // rounding), as does cfitsio built by clang on aarch64; a cfitsio
            // built without FMA (gcc, x86-64 baseline) rounds twice and lands
            // 1 ulp away on a fraction of those pixels. That, and only that,
            // is accepted.
            let quantized = hdu
                .compression
                .as_ref()
                .is_some_and(|c| c.quantize.is_some());
            let mut off_by_one = 0usize;
            let ours32 = image.as_f32().expect("f32 output");
            for (i, (&ours, &ref64)) in ours32.iter().zip(reference.iter()).enumerate() {
                if ref64.is_nan() {
                    assert!(ours.is_nan(), "{at}: pixel {i}: cfitsio undefined, fixi {ours}");
                    continue;
                }
                let theirs = ref64 as f32;
                if ours.to_bits() == theirs.to_bits() {
                    continue;
                }
                let ulps = (ours.to_bits() as i64 - theirs.to_bits() as i64).abs();
                assert!(quantized && ulps == 1, "{at}: pixel {i}: fixi {ours}, cfitsio {theirs}");
                off_by_one += 1;
            }
            if off_by_one > 0 {
                eprintln!(
                    "{at}: {off_by_one} of {} pixels 1 ulp off (cfitsio without fused multiply-add)",
                    image.data.len()
                );
            }
            let nan_ref = reference.iter().filter(|v| v.is_nan()).count();
            assert_eq!(image.nan_count, nan_ref, "{at}: NaN count");

            // Spec 3, f64: cfitsio's doubles, bit for bit (no f32 rounding).
            // Quantized floats: the same 1-ulp FMA caveat as above, in f64.
            let wide = doc
                .read_image(hdu.index, &ReadOptions::output(OutputType::F64))
                .unwrap_or_else(|e| panic!("{at} f64: {e}"));
            let ours64 = wide.data.as_f64().expect("f64 output");
            for (i, (&ours, &ref64)) in ours64.iter().zip(reference.iter()).enumerate() {
                if ref64.is_nan() {
                    assert!(ours.is_nan(), "{at} f64: pixel {i}");
                } else if ours.to_bits() != ref64.to_bits() {
                    let ulps = (ours.to_bits() as i64 - ref64.to_bits() as i64).abs();
                    assert!(quantized && ulps <= 1, "{at} f64: pixel {i}: fixi {ours}, cfitsio {ref64}");
                }
            }

            // Native: stored values; applying `scaling` gives the f64 output
            // exactly (integers), BLANK pixels where f64 has NaN.
            let native = doc
                .read_image(hdu.index, &ReadOptions::output(OutputType::Native))
                .unwrap_or_else(|e| panic!("{at} native: {e}"));
            assert_eq!(native.data.len(), ours64.len(), "{at} native: length");
            if !matches!(native.data, PixelData::F32(_) | PixelData::F64(_)) {
                let stored = native.data.to_f64_vec();
                let (bzero, bscale, blank) = native
                    .scaling
                    .map_or((0.0, 1.0, None), |s| (s.bzero, s.bscale, s.blank));
                for (i, (&x, &w)) in stored.iter().zip(ours64).enumerate() {
                    if blank == Some(x as i64) {
                        assert!(w.is_nan(), "{at} native: blank pixel {i}");
                    } else {
                        assert_eq!((bzero + bscale * x).to_bits(), w.to_bits(), "{at} native: pixel {i}");
                    }
                }
                natives += 1;
            }
            images += 1;
        }
    }
    assert!(images >= 29, "only {images} images compared");
    assert!(natives >= 10, "only {natives} integer images compared in native output");
    eprintln!("cfitsio cross-check: {images} image HDUs identical");
}

/// cfitsio's `fits_read_subset` (TDOUBLE, NaN for undefined pixels) of the
/// box `start..end` every `step` pixels, 0-based / end exclusive like fixi.
fn cfitsio_subset(file: &mut FitsFile, index: usize, start: &[usize], end: &[usize], step: &[usize]) -> Vec<f64> {
    let n = start.len();
    let mut blc: Vec<std::os::raw::c_long> = start.iter().map(|&s| s as std::os::raw::c_long + 1).collect();
    let mut trc: Vec<std::os::raw::c_long> = end.iter().map(|&e| e as std::os::raw::c_long).collect();
    let mut inc: Vec<std::os::raw::c_long> = step.iter().map(|&s| s as std::os::raw::c_long).collect();
    let count: usize = (0..n).map(|d| (end[d] - start[d]).div_ceil(step[d])).product();
    let mut out = vec![0f64; count];
    let (mut status, mut hdutype, mut anynul) = (0, 0, 0);
    let mut nulval = f64::NAN;
    // SAFETY: test-only FFI into cfitsio, buffers sized for the subset.
    unsafe {
        let raw = file.as_raw();
        fitsio::sys::ffmahd(raw, index as i32 + 1, &mut hdutype, &mut status);
        fitsio::sys::ffgsv(
            raw,
            82, // TDOUBLE
            blc.as_mut_ptr(),
            trc.as_mut_ptr(),
            inc.as_mut_ptr(),
            &mut nulval as *mut f64 as *mut std::os::raw::c_void,
            out.as_mut_ptr() as *mut std::os::raw::c_void,
            &mut anynul,
            &mut status,
        );
    }
    assert_eq!(status, 0, "cfitsio subset of HDU {index}: status {status}");
    out
}

/// Partial reads (spec 7) against cfitsio's own subset reads: a box in the
/// middle with stride 1, and the whole image with strides 3 / 2.
#[test]
fn regions_match_cfitsio_subsets() {
    let mut compared = 0;
    for path in fixtures() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let doc = Document::from_bytes(fixi_bytes(&path), &ParseOptions::new(Compliance::Compat)).unwrap();
        let mut file = FitsFile::open(&path).unwrap();
        for hdu in doc.hdus() {
            if !matches!(hdu.kind, HduKind::Image | HduKind::CompressedImage) {
                continue;
            }
            let shape = hdu.shape.clone();
            let n = shape.len();
            let codec = hdu.compression.as_ref().map(|c| c.codec.clone());
            let quantized = hdu.compression.as_ref().is_some_and(|c| c.quantize.is_some());
            let mid = (
                shape.iter().map(|&s| s / 4).collect::<Vec<_>>(),
                shape.iter().map(|&s| (s * 3 / 4).max(s / 4 + 1)).collect::<Vec<_>>(),
                vec![1; n],
            );
            let mut step = vec![3; n];
            step[n - 1] = 2;
            let strided = (vec![0; n], shape.clone(), step);
            for (start, end, step) in [mid, strided] {
                let at = format!("{name} HDU {} {start:?}..{end:?} step {step:?}", hdu.index);
                let options = ReadOptions::output(OutputType::F64)
                    .with_region(fixi::Region::new(start.clone(), end.clone()))
                    .with_stride(step.clone());
                let ours = doc.read_image(hdu.index, &options).unwrap_or_else(|e| panic!("{at}: {e}"));
                let ours = ours.data.as_f64().unwrap();
                let mut reference = cfitsio_subset(&mut file, hdu.index, &start, &end, &step);
                if codec.as_deref() == Some("NOCOMPRESS") {
                    // Same cfitsio 4.6 quirk as above: no BZERO on these tiles.
                    let image = doc.read_image(hdu.index, &ReadOptions::default()).unwrap();
                    let get = |k: &str| image.header.get(k).and_then(fixi::Value::as_f64);
                    let (bzero, bscale) = (get("BZERO").unwrap_or(0.0), get("BSCALE").unwrap_or(1.0));
                    reference.iter_mut().for_each(|v| *v = bzero + bscale * *v);
                }
                assert_eq!(ours.len(), reference.len(), "{at}: length");
                for (i, (&a, &b)) in ours.iter().zip(&reference).enumerate() {
                    if b.is_nan() {
                        assert!(a.is_nan(), "{at}: pixel {i}");
                    } else if a.to_bits() != b.to_bits() {
                        let ulps = (a.to_bits() as i64 - b.to_bits() as i64).abs();
                        assert!(quantized && ulps <= 1, "{at}: pixel {i}: fixi {a}, cfitsio {b}");
                    }
                }
                compared += 1;
            }
        }
    }
    assert!(compared >= 60, "only {compared} subsets compared");
    eprintln!("cfitsio subsets: {compared} region reads identical");
}
