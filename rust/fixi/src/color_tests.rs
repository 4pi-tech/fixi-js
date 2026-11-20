//! RGB XISF images read whole (`ReadOptions::combine_rgb`).

use crate::xisf::tests::{build_xisf, ImageSpec};
use crate::{Document, OutputType, ParseOptions, ReadOptions, Region};

/// A 4 x 2 UInt16 image, planar: channel c holds 100 * (c + 1) + pixel index.
fn planar(channels: usize) -> Vec<u8> {
    (0..channels)
        .flat_map(|c| (0..8).map(move |i| (100 * (c + 1) + i) as u16))
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn doc(color_space: &str, channels: usize, extra_attrs: &str) -> Document {
    let raw = planar(channels);
    let geometry = format!("4:2:{}", channels);
    let mut spec = ImageSpec::gray(&geometry, "UInt16", &raw);
    spec.color_space = color_space;
    spec.extra_attrs = extra_attrs;
    Document::from_bytes(build_xisf(&[spec]), &ParseOptions::default()).expect("parse")
}

#[test]
fn channels_stay_separate_by_default() {
    let d = doc("RGB", 3, "");
    assert_eq!(d.hdus().len(), 3);
    let g = d.read_image(1, &ReadOptions::default()).unwrap();
    assert_eq!(g.shape, vec![4, 2]);
    assert_eq!(g.extname.as_deref(), Some("G"));
    assert!(!g.is_rgb());
}

#[test]
fn rgb_images_are_read_whole_from_any_channel() {
    let d = doc("RGB", 3, "");
    for index in 0..3 {
        let image = d.read_image(index, &ReadOptions::default().with_combine_rgb()).unwrap();
        assert_eq!(image.shape, vec![4, 2, 3]);
        assert_eq!(image.naxis, 3);
        assert!(image.is_rgb());
        assert_eq!(image.index, 0);
        assert_eq!(image.extname, None);
        let data = image.as_f32().unwrap();
        let want: Vec<f32> = (0..3).flat_map(|c| (0..8).map(move |i| (100 * (c + 1) + i) as f32)).collect();
        assert_eq!(data, &want[..]);
        assert_eq!((image.min, image.max), (100.0, 307.0));
        let h = &image.header;
        assert_eq!(h.get_i64("NAXIS"), Some(3));
        assert_eq!(h.get_i64("NAXIS3"), Some(3));
        assert_eq!(h.get_str("CTYPE3"), Some("RGB"));
        assert!(h.get("FIXI_CHANNEL").is_none());
        assert!(h.get("EXTNAME").is_none());
    }
}

#[test]
fn interleaved_storage_and_native_output() {
    // Normal (pixel-interleaved) storage: R G B R G B ...
    let raw: Vec<u8> = (0..8)
        .flat_map(|i| (0..3).map(move |c| (100 * (c + 1) + i) as u16))
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let mut spec = ImageSpec::gray("4:2:3", "UInt16", &raw);
    spec.color_space = "RGB";
    spec.extra_attrs = r#" pixelStorage="Normal""#;
    let d = Document::from_bytes(build_xisf(&[spec]), &ParseOptions::default()).unwrap();
    let image = d.read_image(0, &ReadOptions::output(OutputType::Native).with_combine_rgb()).unwrap();
    assert_eq!(image.data.dtype(), "uint16");
    assert_eq!(image.data.len(), 24);
    assert_eq!(&image.data.as_bytes()[..4], &[100, 0, 101, 0]);
    assert_eq!(&image.data.as_bytes()[16..20], &[200, 0, 201, 0]);
}

#[test]
fn rgba_leaves_alpha_out_and_regions_apply() {
    let d = doc("RGBA", 4, "");
    let options = ReadOptions::default().with_combine_rgb().with_region(Region::new(vec![1, 0], vec![3, 2]));
    let image = d.read_image(3, &options).unwrap();
    assert_eq!(image.shape, vec![2, 2, 3]);
    assert_eq!(image.as_f32().unwrap()[..4], [101.0, 102.0, 105.0, 106.0]);
    // Alpha itself is not part of the colour image.
    assert_eq!(image.as_f32().unwrap()[8..], [301.0, 302.0, 305.0, 306.0]);
}

#[test]
fn other_images_are_read_as_usual() {
    for (space, channels) in [("CIELab", 3), ("Gray", 1)] {
        let d = doc(space, channels, "");
        let image = d.read_image(0, &ReadOptions::default().with_combine_rgb()).unwrap();
        assert_eq!(image.shape, vec![4, 2], "{space}");
        assert!(!image.is_rgb());
    }
}
