//! Malformed input must give `Err`, never a panic: truncations, flipped
//! bytes and random data fed to `Document::from_bytes` and `read_image`.

use crate::{Compliance, Document, ParseOptions, ReadOptions};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn exercise(bytes: Vec<u8>) {
    for compliance in [Compliance::Strict, Compliance::Compat] {
        if let Ok(doc) = Document::from_bytes(bytes.clone(), &ParseOptions::new(compliance)) {
            for i in 0..doc.hdus().len() + 1 {
                let _ = doc.read_image(i, &ReadOptions::default());
                if let Ok(header) = doc.header(i) {
                    let _ = header.to_blocks();
                }
                if let Ok(table) = doc.read_table(i) {
                    for c in 1..=table.columns.len() {
                        let _ = table.column(
                            crate::table::ColumnRef::Index(c),
                            0..table.nrows,
                            &crate::table::ColumnReadOptions::default(),
                        );
                    }
                    let opts = crate::table::BinOptions {
                        dims: (64.0, 64.0),
                        filter: Some("x > 1 && pha=10:200 || abs(y) < 5".to_string()),
                        ..Default::default()
                    };
                    let _ = crate::table::bin_events(&table, &opts);
                }
            }
        }
    }
}

fn fixture(rel: &str) -> Vec<u8> {
    let path = format!("{}/../../test/data/{}", env!("CARGO_MANIFEST_DIR"), rel);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn mutate_and_exercise(seed: u64, original: &[u8], rounds: usize) {
    let mut rng = Rng(seed);
    for _ in 0..rounds {
        let mut bytes = original.to_vec();
        match rng.below(3) {
            0 => bytes.truncate(rng.below(original.len())),
            1 => {
                for _ in 0..1 + rng.below(16) {
                    let at = rng.below(bytes.len());
                    bytes[at] ^= 1 << rng.below(8);
                }
            }
            _ => {
                // Overwrite a header region with random printable bytes.
                let at = rng.below(bytes.len().min(5760));
                for b in bytes.iter_mut().skip(at).take(1 + rng.below(80)) {
                    *b = 32 + (rng.next() % 95) as u8;
                }
            }
        }
        exercise(bytes);
    }
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..300 {
        let len = rng.below(9000);
        let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        exercise(bytes);
    }
    // Random data behind valid signatures.
    for prefix in [&b"SIMPLE  =                    T"[..], &b"XISF0100"[..]] {
        for _ in 0..100 {
            let mut bytes = prefix.to_vec();
            bytes.extend((0..rng.below(6000)).map(|_| rng.next() as u8));
            exercise(bytes);
        }
    }
}

#[test]
fn mutated_fits_fixtures_never_panic() {
    for (i, rel) in [
        "fits/U10320.fits",
        "fits/M31.fits",
        "fits/arc001.fts",
        "fits/blank-i16.fits",
    ]
    .iter()
    .enumerate()
    {
        mutate_and_exercise(0xD1B5_4A32_D192_ED03 + i as u64, &fixture(rel), 150);
    }
}

#[test]
fn mutated_compressed_fixtures_never_panic() {
    // Cuts at random offsets, flipped bits in the heap and headers.
    let fixtures = [
        "compressed/tiles/int16.rice.fits.fz",
        "compressed/tiles/int16.gzip2.fits.fz",
        "compressed/tiles/int16.none.fits.fz",
        "compressed/tiles/int16.tiles2d.rice.fits.fz",
        "compressed/tiles/float.q4.d2.fits.fz",
        "compressed/tiles/float.lossless.fits.fz",
        "compressed/tiles/mask.plio.fits.fz",
        "compressed/tiles/int16.hcomp.fits.fz",
        "compressed/tiles/int16.hcomp.s4.smooth.fits.fz",
        "compressed/tiles/float.hcomp.q4.fits.fz",
    ];
    for (i, rel) in fixtures.iter().enumerate() {
        mutate_and_exercise(0x2545_F491_4F6C_DD1D + i as u64, &fixture(rel), 60);
    }
}

#[test]
fn every_compressed_fixture_decodes() {
    let dir = format!("{}/../../test/data/compressed/tiles", env!("CARGO_MANIFEST_DIR"));
    let mut decoded = 0;
    for entry in std::fs::read_dir(&dir).expect("tiles dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("fz") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let doc = Document::from_bytes(std::fs::read(&path).unwrap(), &ParseOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let hdu = &doc.hdus()[1];
        assert_eq!(hdu.kind, crate::HduKind::CompressedImage, "{name}");
        match doc.read_image(1, &ReadOptions::default()) {
            Ok(image) => {
                assert_eq!(image.data.len(), image.shape.iter().product::<usize>(), "{name}");
                decoded += 1;
            }
            Err(e) => panic!("{name}: {e}"),
        }
    }
    assert!(decoded >= 18, "{decoded} compressed fixtures decoded");
}

#[test]
fn mutated_tables_never_panic() {
    for (i, rel) in [
        "tables/events.fits",
        "tables/columns.fits",
        "tables/ascii.fits",
        "fits/header-conventions.fits",
        "fits/arc001.fts",
    ]
    .iter()
    .enumerate()
    {
        let bytes = fixture(rel);
        // events.fits is 200 kB: mutate its first 30 kB (headers, rows).
        let cut = &bytes[..bytes.len().min(30_000)];
        mutate_and_exercise(0x9E37_79B9_7F4A_7C15 + i as u64, cut, 120);
    }
}

#[cfg(feature = "xisf")]
#[test]
fn mutated_xisf_header_never_panics() {
    // The fixture is 16 MB: mutate a copy cut after its XML header and the
    // start of the attachment.
    let full = fixture("xisf/MasterDark480s2x2.xisf");
    let header_len = u32::from_le_bytes([full[8], full[9], full[10], full[11]]) as usize;
    let cut = &full[..(16 + header_len + 4096).min(full.len())];
    mutate_and_exercise(0x5DEE_CE66_D0F1_1EE5, cut, 150);
}
