//! Partial reads (spec 7): every region / stride read equals the matching
//! slice of a full read, byte for byte, for every fixture and output type.

use crate::fits::tiled::TILES_DECODED;
use crate::{Document, OutputType, ParseOptions, ReadOptions, Region};

fn fixture(rel: &str) -> Document {
    let path = format!("{}/../../test/data/{}", env!("CARGO_MANIFEST_DIR"), rel);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    Document::from_bytes(bytes, &ParseOptions::default()).expect("parse")
}

/// Bytes of the selected samples of `full` (independent of the library's
/// own selection code): along axis d, start[d] + k * step[d], k < count[d].
fn slice(
    full: &[u8],
    size: usize,
    shape: &[usize],
    start: &[usize],
    step: &[usize],
    count: &[usize],
) -> Vec<u8> {
    let total: usize = count.iter().product();
    let mut out = Vec::with_capacity(total * size);
    for o in 0..total {
        let (mut rem, mut src, mut stride) = (o, 0, 1);
        for d in 0..shape.len() {
            let k = rem % count[d];
            rem /= count[d];
            src += (start[d] + k * step[d]) * stride;
            stride *= shape[d];
        }
        out.extend_from_slice(&full[src * size..(src + 1) * size]);
    }
    out
}

/// Region read == slice of full read, in every output type; statistics over
/// the region only.
fn check(doc: &Document, index: usize, start: &[usize], end: &[usize], step: &[usize], what: &str) {
    let shape = doc.hdus()[index].shape.clone();
    let count: Vec<usize> = (0..shape.len())
        .map(|d| (end[d] - start[d]).div_ceil(step[d]))
        .collect();
    for output in [OutputType::F32, OutputType::F64, OutputType::Native] {
        let full = doc
            .read_image(index, &ReadOptions::output(output))
            .expect("full read");
        let options = ReadOptions::output(output)
            .with_region(Region::new(start.to_vec(), end.to_vec()))
            .with_stride(step.to_vec());
        let part = doc
            .read_image(index, &options)
            .unwrap_or_else(|e| panic!("{what} {output:?}: {e}"));
        let size = full.data.sample_size();
        let want = slice(&full.data.as_bytes(), size, &shape, start, step, &count);
        assert_eq!(part.data.as_bytes(), want, "{what} {output:?}: pixels");
        assert_eq!(part.data.dtype(), full.data.dtype());
        assert_eq!(&part.shape[..count.len()], &count[..], "{what}: shape");
        assert_eq!(part.scaling, full.scaling, "{what}: scaling");

        // Statistics over the returned pixels (F64 makes them easy to redo).
        if output == OutputType::F64 {
            let values: Vec<f64> = part.data.to_f64_vec();
            let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
            assert_eq!(
                part.nan_count,
                values.iter().filter(|v| v.is_nan()).count(),
                "{what}: NaN count"
            );
            if let (Some(lo), Some(hi)) = (
                finite.iter().copied().reduce(f64::min),
                finite.iter().copied().reduce(f64::max),
            ) {
                assert_eq!((part.min, part.max), (lo, hi), "{what}: min / max");
            }
        }
    }
}

#[test]
fn regions_of_every_fixture_match_the_full_read() {
    let fixtures = [
        "fits/U10320.fits",
        "fits/WFPC2ASSNu5780205bx.fits",
        "fits/WEO-M57-Ha-raw-crop.fits",
        "fits/blank-i16.fits",
        "fits/cube-5.fits",
        "compressed/tiles/int16.rice.fits.fz",
        "compressed/tiles/int16.gzip1.fits.fz",
        "compressed/tiles/int16.gzip2.fits.fz",
        "compressed/tiles/int16.none.fits.fz",
        "compressed/tiles/int16.tiles2d.rice.fits.fz",
        "compressed/tiles/int16-blank.rice.fits.fz",
        "compressed/tiles/int16.hcomp.fits.fz",
        "compressed/tiles/int16.hcomp.s4.smooth.fits.fz",
        "compressed/tiles/mask.plio.fits.fz",
        "compressed/tiles/float.q4.d1.fits.fz",
        "compressed/tiles/float.q4.d2.fits.fz",
        "compressed/tiles/float.tiles2d.d1.fits.fz",
        "compressed/tiles/float.lossless.fits.fz",
        "compressed/tiles/float.hcomp.q4.fits.fz",
        "compressed/tiles/withnulls.rice.fits.fz",
        "compressed/tiles/cube.rice.fits.fz",
    ];
    for rel in fixtures {
        let doc = fixture(rel);
        let index = doc
            .hdus()
            .iter()
            .position(|h| {
                matches!(
                    h.kind,
                    crate::HduKind::Image | crate::HduKind::CompressedImage
                )
            })
            .expect("an image");
        let shape = doc.hdus()[index].shape.clone();
        let n = shape.len();
        // A box in the middle, stride 1; the whole image with stride 3 / 2;
        // a single pixel; the last row / column.
        let mid_start: Vec<usize> = shape.iter().map(|&s| s / 4).collect();
        let mid_end: Vec<usize> = shape.iter().map(|&s| (s * 3 / 4).max(s / 4 + 1)).collect();
        check(
            &doc,
            index,
            &mid_start,
            &mid_end,
            &vec![1; n],
            &format!("{rel} middle"),
        );
        let mut step = vec![3; n];
        step[n - 1] = 2;
        check(
            &doc,
            index,
            &vec![0; n],
            &shape,
            &step,
            &format!("{rel} stride"),
        );
        let one: Vec<usize> = shape.iter().map(|&s| s - 1).collect();
        check(
            &doc,
            index,
            &one,
            &shape,
            &vec![1; n],
            &format!("{rel} last pixel"),
        );
        if n >= 2 {
            let mut start = vec![0; n];
            start[1] = shape[1] - 1;
            let mut st = vec![1; n];
            st[0] = 7;
            check(&doc, index, &start, &shape, &st, &format!("{rel} last row"));
        }
    }
}

#[test]
fn cube_planes_hold_their_own_values() {
    for rel in ["fits/cube-5.fits", "compressed/tiles/cube.rice.fits.fz"] {
        let doc = fixture(rel);
        let index = if rel.ends_with(".fz") { 1 } else { 0 };
        for k in 0..5 {
            let image = doc
                .read_image(
                    index,
                    &ReadOptions::output(OutputType::Native).with_region(Region::plane(k)),
                )
                .unwrap();
            assert_eq!(image.shape, vec![40, 30, 1], "{rel}");
            let crate::PixelData::U16(v) = &image.data else {
                panic!("{rel}: {}", image.data.dtype())
            };
            for (i, &p) in v.iter().enumerate() {
                let (x, y) = (i % 40, i / 40);
                assert_eq!(
                    p as usize,
                    1000 + 100 * k + x + 40 * y,
                    "{rel} plane {k} ({x}, {y})"
                );
            }
            assert_eq!(image.header.get("NAXIS3"), Some(&crate::Value::Int(1)));
        }
        assert!(doc
            .read_image(index, &ReadOptions::default().with_region(Region::plane(5)))
            .is_err());
    }
}

#[test]
fn only_intersecting_tiles_are_decompressed() {
    // 300 x 200 in 64 x 48 tiles: 5 x 5 = 25 tiles.
    let doc = fixture("compressed/tiles/int16.tiles2d.rice.fits.fz");
    let count = |options: &ReadOptions| {
        TILES_DECODED.with(|c| c.set(0));
        doc.read_image(1, options).expect("read");
        TILES_DECODED.with(|c| c.get())
    };
    assert_eq!(count(&ReadOptions::default()), 25);
    // A 64 x 64 box straddling tiles x 0-1 and y 0-1.
    let region = Region::new(vec![10, 10], vec![74, 74]);
    assert_eq!(count(&ReadOptions::default().with_region(region)), 4);
    // Inside a single tile.
    assert_eq!(
        count(&ReadOptions::default().with_region(Region::new(vec![70, 50], vec![100, 90]))),
        1
    );
    // A row: the 5 tiles across.
    assert_eq!(
        count(&ReadOptions::default().with_region(Region::rows(100, 101))),
        5
    );
    // Stride 64 along x picks columns 0, 64, 128, ...: one per tile column.
    let options = ReadOptions::default()
        .with_region(Region::rows(0, 1))
        .with_stride(vec![64]);
    assert_eq!(count(&options), 5);
}

#[test]
fn thumbnails_use_one_stride_and_plane_zero() {
    let doc = fixture("fits/WEO-M57-Ha-raw-crop.fits");
    let thumb = doc.read_thumbnail(0, 100).unwrap();
    assert_eq!(thumb.shape, vec![94, 94]); // stride 11 on 1024
    let same = doc
        .read_image(0, &ReadOptions::default().with_stride(vec![11, 11]))
        .unwrap();
    assert_eq!(thumb.data, same.data);
    let cube = fixture("fits/cube-5.fits");
    let thumb = cube.read_thumbnail(0, 10).unwrap();
    assert_eq!(thumb.shape, vec![10, 8, 1]); // stride 4
    assert!(cube.read_thumbnail(0, 0).is_err());
}
