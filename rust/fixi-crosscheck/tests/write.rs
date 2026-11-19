//! Writing (spec 8): files written by fixi, read by cfitsio. Every image
//! fixture is written back, plus edge cases; cfitsio must verify the
//! checksums (`ffvcks`), read every keyword with the same value and every
//! pixel with the same value, and `fitsverify` (if installed) must report no
//! error and no warning.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_long};
use std::path::{Path, PathBuf};

use fitsio::FitsFile;
use fixi::{
    Card, Compliance, Document, FitsWriter, Header, OutputType, ParseOptions, PixelData, ReadOptions, Value,
    WriteImageOptions,
};

const TDOUBLE: c_int = 82;

fn fixtures() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if [".fits", ".fts", ".fz", ".xisf"].iter().any(|e| name.ends_with(e)) {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data"), &mut out);
    out.sort();
    out
}

fn out_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("written");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Written files: every fixture image (stored values, header as read), with
/// the file it came from, and the edge cases of the spec.
fn written() -> Vec<(String, Vec<u8>, Option<PathBuf>)> {
    let mut files = Vec::new();
    for path in fixtures() {
        let doc = Document::from_bytes(std::fs::read(&path).unwrap(), &ParseOptions::default()).unwrap();
        for hdu in doc.hdus() {
            let Ok(image) = doc.read_image(hdu.index, &ReadOptions::output(OutputType::Native)) else {
                continue;
            };
            let mut w = FitsWriter::new();
            let options = WriteImageOptions {
                scaling: image.scaling.map(|s| (s.bzero, s.bscale)),
                blank: image.scaling.and_then(|s| s.blank),
                ..Default::default()
            };
            w.add_image(&image.header, &image.data, &options).unwrap();
            let name = format!(
                "{}-{}.fits",
                path.file_name().unwrap().to_string_lossy().replace('.', "_"),
                hdu.index
            );
            files.push((name, w.finish().unwrap(), Some(path.clone())));
        }
    }

    let h = |cards: Vec<Card>| Header::from_cards(cards, Vec::new());
    let default = WriteImageOptions::default();

    let mut w = FitsWriter::new();
    w.add_empty_primary(&h(vec![
        Card::new("ESO DET CHIP NAME", Value::String("CCD-44".into()), Some("HIERARCH")),
        Card::new(
            "LONGSTR",
            Value::String(format!("{} it's long", "abcdefghij".repeat(20))),
            Some("200+ characters over CONTINUE cards"),
        ),
        Card::commentary("HISTORY", "written by fixi"),
    ]))
    .unwrap();
    w.add_image(&Header::default(), &PixelData::U16(vec![0, 1, 32768, 65535]), &default).unwrap();
    w.add_image(&Header::default(), &PixelData::U64(vec![0, 1, 1 << 63, u64::MAX]), &default).unwrap();
    w.add_image(&Header::default(), &PixelData::F32(vec![1.0, f32::NAN, -0.0, f32::INFINITY]), &default).unwrap();
    files.push(("empty-primary-3-ext.fits".into(), w.finish().unwrap(), None));

    let mut w = FitsWriter::new();
    let one = WriteImageOptions {
        shape: Some(vec![1, 1]),
        ..Default::default()
    };
    w.add_image(&Header::default(), &PixelData::I8(vec![-5]), &one).unwrap();
    files.push(("one-by-one.fits".into(), w.finish().unwrap(), None));

    let mut w = FitsWriter::new();
    let scaled = WriteImageOptions {
        bitpix: Some(16),
        scaling: Some((1000.0, 0.25)),
        blank: Some(-32768),
        shape: Some(vec![3, 2]),
        ..Default::default()
    };
    w.add_image(
        &Header::default(),
        &PixelData::F64(vec![1000.0, 1000.25, f64::NAN, 999.0, 9191.75, 0.0]),
        &scaled,
    )
    .unwrap();
    files.push(("nan-with-blank.fits".into(), w.finish().unwrap(), None));
    files
}

fn text(buf: &[c_char]) -> String {
    // SAFETY: cfitsio NUL-terminates what it writes.
    unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
}

#[test]
fn written_files_read_identically_in_cfitsio() {
    let dir = out_dir();
    let (mut hdus, mut keys, mut pixels) = (0, 0, 0);
    let files = written();
    for (name, bytes, _) in &files {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let doc = Document::from_bytes(bytes.clone(), &ParseOptions::new(Compliance::Strict)).unwrap();
        assert!(doc.verify_checksums().unwrap().is_empty(), "{name}");
        let mut file = FitsFile::open(&path).unwrap();
        // SAFETY: test-only FFI into cfitsio; buffers sized for what is read.
        let raw = unsafe { file.as_raw() };
        for hdu in doc.hdus() {
            let what = format!("{name} HDU {}", hdu.index);
            let (mut status, mut hdutype) = (0, 0);
            unsafe { fitsio::sys::ffmahd(raw, hdu.index as c_int + 1, &mut hdutype, &mut status) };
            assert_eq!(status, 0, "{what}");

            let (mut dataok, mut hduok) = (0, 0);
            unsafe { fitsio::sys::ffvcks(raw, &mut dataok, &mut hduok, &mut status) };
            assert_eq!((status, dataok, hduok), (0, 1, 1), "{what}: cfitsio checksum verification");

            let mut seen = std::collections::HashSet::new();
            for card in hdu.header.iter().filter(|c| c.has_value()) {
                if !seen.insert(card.keyword.clone()) {
                    continue;
                }
                let key = CString::new(card.keyword.as_str()).unwrap();
                let (mut comm, mut status) = ([0 as c_char; 128], 0);
                let at = format!("{what} {}", card.keyword);
                match card.value.as_ref().unwrap() {
                    Value::Int(v) => {
                        let mut out = 0i64;
                        unsafe { fitsio::sys::ffgkyjj(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out), (0, *v), "{at}");
                    }
                    Value::Float(v) => {
                        let mut out = 0f64;
                        unsafe { fitsio::sys::ffgkyd(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out.to_bits()), (0, v.to_bits()), "{at}: {out} vs {v}");
                    }
                    Value::Bool(v) => {
                        let mut out = -1;
                        unsafe { fitsio::sys::ffgkyl(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out != 0), (0, *v), "{at}");
                    }
                    Value::String(v) => {
                        let mut ptr: *mut c_char = std::ptr::null_mut();
                        unsafe { fitsio::sys::ffgkls(raw, key.as_ptr(), &mut ptr, comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{at}");
                        let out = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
                        unsafe { fitsio::sys::fffree(ptr.cast(), &mut status) };
                        assert_eq!(&out, v, "{at}");
                    }
                    other => {
                        let mut val = [0 as c_char; 128];
                        unsafe { fitsio::sys::ffgkey(raw, key.as_ptr(), val.as_mut_ptr(), comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{at}");
                        if let Value::BigInt(t) = other {
                            assert_eq!(text(&val).trim(), t, "{at}");
                        }
                    }
                }
                keys += 1;
            }

            let Ok(image) = doc.read_image(hdu.index, &ReadOptions::output(OutputType::F64)) else {
                continue;
            };
            let PixelData::F64(ours) = &image.data else { unreachable!() };
            let n = ours.len();
            let mut theirs = vec![0f64; n];
            let (mut nulval, mut anynul) = (f64::NAN, 0);
            unsafe {
                fitsio::sys::ffgpv(
                    raw,
                    TDOUBLE,
                    1,
                    n as i64,
                    (&mut nulval as *mut f64).cast(),
                    theirs.as_mut_ptr().cast(),
                    &mut anynul,
                    &mut status,
                )
            };
            assert_eq!(status, 0, "{what}: ffgpv");
            // cfitsio reads every IEEE special value (NaN, ±Inf) as undefined.
            for (i, (a, b)) in ours.iter().zip(&theirs).enumerate() {
                assert!(
                    a.to_bits() == b.to_bits() || (!a.is_finite() && b.is_nan()),
                    "{what}: pixel {i}: fixi {a}, cfitsio {b}"
                );
            }
            pixels += n;
            hdus += 1;
            let _ = c_long::default();
        }
    }
    eprintln!(
        "cfitsio reads fixi's files: {} files, {hdus} image HDUs, {keys} keywords, {pixels} pixels identical, checksums valid",
        files.len()
    );
    assert!(hdus > 35);
}

/// `fitsverify -q` counts: (warnings, errors); (0, 0) when OK.
fn fitsverify(path: &Path) -> Option<(usize, usize)> {
    let out = std::process::Command::new("fitsverify").arg("-q").arg(path).output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if line.starts_with("verification OK") {
        return Some((0, 0));
    }
    let n = |word: &str| -> usize {
        let words: Vec<&str> = line.split_whitespace().collect();
        words
            .iter()
            .position(|w| w.trim_end_matches(',').starts_with(word))
            .and_then(|i| words[i - 1].parse().ok())
            .unwrap_or(usize::MAX)
    };
    Some((n("warning"), n("error")))
}

/// fitsverify finds nothing in a written file that it did not find in the
/// file it came from (some fixtures carry their own defects, e.g. a
/// malformed DATE-OBS), and nothing at all in the synthetic files.
#[test]
fn fitsverify_accepts_written_files() {
    let dir = out_dir().join("fitsverify");
    std::fs::create_dir_all(&dir).unwrap();
    let probe = dir.join("probe.fits");
    let mut w = FitsWriter::new();
    w.add_image(&Header::default(), &PixelData::U8(vec![1]), &WriteImageOptions::default()).unwrap();
    std::fs::write(&probe, w.finish().unwrap()).unwrap();
    if fitsverify(&probe).is_none() {
        eprintln!("fitsverify not installed: skipped (brew install cfitsio / apt install fitsverify)");
        return;
    }
    let (mut clean, mut inherited) = (0, 0);
    for (name, bytes, source) in written() {
        let path = dir.join(&name);
        std::fs::write(&path, &bytes).unwrap();
        let ours = fitsverify(&path).unwrap();
        let allowed = match &source {
            Some(src) if src.extension().is_some_and(|e| e == "fits" || e == "fts") => fitsverify(src).unwrap(),
            _ => (0, 0),
        };
        assert!(
            ours.0 <= allowed.0 && ours.1 <= allowed.1,
            "{name}: fitsverify {} warnings / {} errors, source {} / {}",
            ours.0,
            ours.1,
            allowed.0,
            allowed.1
        );
        if ours == (0, 0) {
            clean += 1;
        } else {
            inherited += 1;
        }
    }
    eprintln!("fitsverify: {clean} written files clean, {inherited} with only their source's own findings");
}
