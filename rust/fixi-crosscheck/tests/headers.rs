//! Headers (spec 4): every value keyword of every FITS fixture read by
//! cfitsio's own keyword readers (`ffgkyjj`, `ffgkyd`, `ffgkyl`, `ffgkls`
//! for long strings, `ffgkym` for complex values, `ffgkey` for the raw text),
//! `HIERARCH` keywords included (cfitsio looks them up by the name without
//! the prefix).

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

use fitsio::FitsFile;
use fixi::{CardKind, Compliance, Document, ParseOptions, Value};

fn fixtures() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.ends_with(".fits") || name.ends_with(".fts") || name.ends_with(".fz") {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data"),
        &mut out,
    );
    out.sort();
    out
}

fn text(buf: &[c_char]) -> String {
    // SAFETY: cfitsio NUL-terminates the strings it writes.
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[test]
fn every_keyword_matches_cfitsio() {
    let (mut keywords, mut long_strings, mut hierarch) = (0, 0, 0);
    for path in fixtures() {
        let name = path.display().to_string();
        let doc = Document::from_bytes(
            std::fs::read(&path).unwrap(),
            &ParseOptions::new(Compliance::Strict),
        )
        .unwrap();
        let mut file = FitsFile::open(&path).unwrap();
        // SAFETY: test-only FFI into cfitsio; buffers are FLEN_VALUE /
        // FLEN_COMMENT (71 / 73) or larger.
        let raw = unsafe { file.as_raw() };
        for hdu in doc.hdus() {
            let (mut status, mut hdutype) = (0 as c_int, 0 as c_int);
            unsafe { fitsio::sys::ffmahd(raw, hdu.index as c_int + 1, &mut hdutype, &mut status) };
            assert_eq!(status, 0, "{name}: ffmahd");
            let mut seen = std::collections::HashSet::new();
            for card in hdu.header.iter().filter(|c| c.has_value()) {
                if !seen.insert(card.keyword.clone()) {
                    continue; // cfitsio, like fixi, reads the first one
                }
                let what = format!("{name} HDU {} {}", hdu.index, card.keyword);
                let key = CString::new(card.keyword.as_str()).unwrap();
                let mut comm = [0 as c_char; 128];
                let mut status = 0;
                match card.value.as_ref().unwrap() {
                    Value::Int(v) => {
                        let mut out = 0i64;
                        unsafe { fitsio::sys::ffgkyjj(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out), (0, *v), "{what}");
                    }
                    Value::Float(v) => {
                        let mut out = 0f64;
                        unsafe { fitsio::sys::ffgkyd(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{what}");
                        assert_eq!(out.to_bits(), v.to_bits(), "{what}: fixi {v}, cfitsio {out}");
                    }
                    Value::Bool(v) => {
                        let mut out: c_int = -1;
                        unsafe { fitsio::sys::ffgkyl(raw, key.as_ptr(), &mut out, comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out != 0), (0, *v), "{what}");
                    }
                    Value::String(v) => {
                        let mut ptr: *mut c_char = std::ptr::null_mut();
                        unsafe { fitsio::sys::ffgkls(raw, key.as_ptr(), &mut ptr, comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{what}");
                        let out = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
                        unsafe { fitsio::sys::fffree(ptr.cast(), &mut status) };
                        // cfitsio keeps leading blanks and trims trailing ones, as fixi does.
                        assert_eq!(&out, v, "{what}");
                        if card.raw.len() > 1 {
                            long_strings += 1;
                        }
                    }
                    Value::Complex(re, im) => {
                        let mut out = [0f64; 2];
                        unsafe { fitsio::sys::ffgkym(raw, key.as_ptr(), out.as_mut_ptr(), comm.as_mut_ptr(), &mut status) };
                        assert_eq!((status, out), (0, [*re, *im]), "{what}");
                    }
                    Value::BigInt(v) => {
                        let mut val = [0 as c_char; 128];
                        unsafe { fitsio::sys::ffgkey(raw, key.as_ptr(), val.as_mut_ptr(), comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{what}");
                        assert_eq!(text(&val).trim().trim_start_matches('+'), v, "{what}");
                    }
                    Value::Undefined => {
                        let mut val = [0 as c_char; 128];
                        unsafe { fitsio::sys::ffgkey(raw, key.as_ptr(), val.as_mut_ptr(), comm.as_mut_ptr(), &mut status) };
                        assert_eq!(status, 0, "{what}");
                        assert_eq!(text(&val).trim(), "", "{what}");
                    }
                }
                // Comments of one-line cards (cfitsio returns the first
                // card's comment for a long string; fixi the last one's).
                if card.raw.len() == 1 {
                    assert_eq!(
                        text(&comm).trim(),
                        card.comment.as_deref().unwrap_or("").trim(),
                        "{what}: comment"
                    );
                }
                if card.kind == CardKind::Hierarch {
                    hierarch += 1;
                }
                keywords += 1;
            }
        }
    }
    eprintln!(
        "cfitsio headers: {keywords} keywords identical ({hierarch} HIERARCH, {long_strings} CONTINUE strings)"
    );
    assert!(keywords > 1000 && hierarch > 50 && long_strings >= 1);
}
