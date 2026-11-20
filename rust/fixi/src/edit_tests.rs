//! Header editing (spec 11, phase 1): the file comes back as parts, the data
//! untouched, untouched cards byte for byte, checksums kept valid.

use crate::header::Card;
use crate::{
    CardEdit, ChecksumPolicy, Document, EditableCard, Error, FitsWriter, Header, HeaderEditOptions, Part, ParseOptions,
    PixelData, ReadOptions, Value, WriteImageOptions,
};

/// A FITS file from header lines (END and padding added) and data bytes.
fn fits(cards: &[&str], data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = cards.iter().flat_map(|c| format!("{:<80}", c).into_bytes()).collect();
    out.extend_from_slice(format!("{:<80}", "END").as_bytes());
    out.resize(out.len().div_ceil(2880) * 2880, b' ');
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(2880) * 2880, 0);
    out
}

const PLAIN: &[&str] = &[
    "SIMPLE  =                    T / conforms",
    "BITPIX  =                   16",
    "NAXIS   =                    2",
    "NAXIS1  =                    4",
    "NAXIS2  =                    2",
    "OBJECT  = 'M27     '           / target name",
    "EXPTIME =          1.50000E+01 / seconds, as written",
    "BZERO   =                32768",
    "BSCALE  =                    1",
    "HISTORY taken at the observatory",
    "FILTER  = 'L       '",
];

fn data() -> Vec<u8> {
    (0u16..8).flat_map(|v| ((v * 1000) as i16).to_be_bytes()).collect()
}

fn doc(bytes: &[u8]) -> Document {
    Document::from_bytes(bytes.to_vec(), &ParseOptions::default()).expect("parse")
}

/// The parts, put together against the original.
fn assemble(original: &[u8], parts: &[Part]) -> Vec<u8> {
    parts
        .iter()
        .flat_map(|p| match p {
            Part::Bytes(b) => b.clone(),
            Part::Source { start, end } => original[*start as usize..*end as usize].to_vec(),
        })
        .collect()
}

/// Every editable card, unchanged, in order.
fn same(cards: &[EditableCard]) -> Vec<CardEdit> {
    cards
        .iter()
        .map(|c| CardEdit { keyword: c.keyword.clone(), value: c.value.clone(), comment: c.comment.clone(), original: Some(c.position) })
        .collect()
}

fn edit(bytes: &[u8], index: usize, edits: &[CardEdit], options: &HeaderEditOptions) -> Result<(Vec<u8>, Vec<crate::Warning>), Error> {
    let d = doc(bytes);
    let result = d.edit_header(index, edits, options)?;
    let out = assemble(bytes, &result.parts);
    assert_eq!(out.len() as u64, result.length);
    Ok((out, result.warnings))
}

#[test]
fn the_editable_cards_leave_the_structure_out() {
    let cards = doc(&fits(PLAIN, &data())).editable_cards(0).unwrap();
    let keys: Vec<&str> = cards.iter().map(|c| c.keyword.as_str()).collect();
    assert_eq!(keys, ["OBJECT", "EXPTIME", "HISTORY", "FILTER"]);
    assert_eq!(cards[0].value, Some(Value::String("M27".into())));
    assert_eq!(cards[0].comment.as_deref(), Some("target name"));
    assert_eq!(cards.iter().map(|c| c.position).collect::<Vec<_>>(), [0, 1, 2, 3]);
}

#[test]
fn nothing_changed_gives_the_same_file_byte_for_byte() {
    let bytes = fits(PLAIN, &data());
    let edits = same(&doc(&bytes).editable_cards(0).unwrap());
    let (out, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert_eq!(out, bytes, "BZERO / BSCALE stay where they were, 1.50000E+01 as written");
    assert!(warnings.is_empty());
}

#[test]
fn changed_added_removed_and_reordered_cards() {
    let bytes = fits(PLAIN, &data());
    let cards = doc(&bytes).editable_cards(0).unwrap();
    let mut edits = same(&cards);
    edits[0].value = Some(Value::String("M31".into())); // OBJECT
    edits.remove(3); // FILTER
    edits.swap(1, 2); // HISTORY before EXPTIME
    edits.push(CardEdit { keyword: "OBSERVER".into(), value: Some(Value::String("me".into())), comment: Some("who".into()), original: None });
    edits.push(CardEdit { keyword: "AIRMASS".into(), value: Some(Value::Float(1.25)), comment: None, original: None });
    let (out, _) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();

    let back = doc(&out);
    let header = back.header(0).unwrap();
    assert_eq!(header.get_str("OBJECT"), Some("M31"));
    assert_eq!(header.get_str("OBSERVER"), Some("me"));
    assert_eq!(header.get_f64("AIRMASS"), Some(1.25));
    assert!(header.get("FILTER").is_none());
    let order: Vec<&str> = header.iter().map(|c| c.keyword.as_str()).collect();
    // A locked card stays before the editable card that followed it in the
    // file (BZERO / BSCALE came before HISTORY, so they move up with it).
    assert_eq!(&order[5..10], ["OBJECT", "BZERO", "BSCALE", "HISTORY", "EXPTIME"], "{order:?}");
    // Untouched EXPTIME keeps its line, the data its bytes and offset.
    let text = String::from_utf8_lossy(&out[..2880]);
    assert!(text.contains("EXPTIME =          1.50000E+01 / seconds, as written"));
    assert_eq!(&out[2880..], &bytes[2880..]);
    let a = doc(&bytes).read_image(0, &ReadOptions::default()).unwrap();
    let b = back.read_image(0, &ReadOptions::default()).unwrap();
    assert_eq!(a.data, b.data);
}

#[test]
fn long_strings_hierarch_and_long_commentary() {
    let bytes = fits(PLAIN, &data());
    let mut edits = same(&doc(&bytes).editable_cards(0).unwrap());
    let long = "a very long string value that cannot possibly fit in one single eighty-column card, so it continues";
    edits.push(CardEdit { keyword: "NOTES".into(), value: Some(Value::String(long.into())), comment: None, original: None });
    edits.push(CardEdit { keyword: "ESO DET DIT".into(), value: Some(Value::Float(1.5)), comment: Some("exposure".into()), original: None });
    let history = "x".repeat(150);
    edits.push(CardEdit { keyword: "HISTORY".into(), value: None, comment: Some(history.clone()), original: None });
    let (out, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert_eq!(warnings.iter().map(|w| w.code).collect::<Vec<_>>(), ["commentary_split"]);
    let header = doc(&out).header(0).unwrap();
    assert_eq!(header.get_str("NOTES"), Some(long));
    assert_eq!(header.get_f64("ESO DET DIT"), Some(1.5));
    assert_eq!(header.history().collect::<String>(), format!("taken at the observatory{history}"));
    assert!(String::from_utf8_lossy(&out[..5760]).contains("CONTINUE"));
}

#[test]
fn locked_managed_and_invalid_cards_are_refused() {
    let bytes = fits(PLAIN, &data());
    let d = doc(&bytes);
    let base = same(&d.editable_cards(0).unwrap());
    let cases = [
        CardEdit { keyword: "BITPIX".into(), value: Some(Value::Int(8)), comment: None, original: None },
        CardEdit { keyword: "NAXIS1".into(), value: Some(Value::Int(9)), comment: None, original: None },
        CardEdit { keyword: "BZERO".into(), value: Some(Value::Int(0)), comment: None, original: None },
        CardEdit { keyword: "CHECKSUM".into(), value: Some(Value::String("x".into())), comment: None, original: None },
        CardEdit { keyword: "BAD=KEY".into(), value: Some(Value::Int(1)), comment: None, original: None },
        CardEdit { keyword: "PI".into(), value: Some(Value::Float(f64::NAN)), comment: None, original: None },
        CardEdit { keyword: "NAME".into(), value: Some(Value::String("é".into())), comment: None, original: None },
        CardEdit { keyword: "HISTORY".into(), value: Some(Value::Int(1)), comment: None, original: None },
        CardEdit { keyword: "LONGKEYWORD".into(), value: None, comment: Some("text".into()), original: None },
    ];
    for case in cases {
        let mut edits = base.clone();
        edits.push(case.clone());
        let err = d.edit_header(0, &edits, &HeaderEditOptions::default()).unwrap_err();
        assert!(matches!(err, Error::InvalidArgument(_)), "{case:?}: {err:?}");
        assert!(err.to_string().contains("HDU 0"), "{err}");
    }
}

#[test]
fn a_growing_header_moves_the_data_by_whole_blocks() {
    let bytes = fits(PLAIN, &data());
    let mut edits = same(&doc(&bytes).editable_cards(0).unwrap());
    for i in 0..40 {
        edits.push(CardEdit { keyword: format!("KEY{i}"), value: Some(Value::Int(i)), comment: None, original: None });
    }
    let (out, _) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert_eq!(out.len(), bytes.len() + 2880);
    assert_eq!(&out[5760..], &bytes[2880..]);
    let back = doc(&out);
    assert_eq!(back.header(0).unwrap().get_i64("KEY39"), Some(39));
    assert_eq!(back.read_image(0, &ReadOptions::default()).unwrap().data, doc(&bytes).read_image(0, &ReadOptions::default()).unwrap().data);

    // And shrinking back.
    let fewer = same(&back.editable_cards(0).unwrap())[..4].to_vec();
    let (shrunk, _) = edit(&out, 0, &fewer, &HeaderEditOptions::default()).unwrap();
    assert_eq!(shrunk, bytes);
}

fn written(checksum: bool, hdus: usize) -> Vec<u8> {
    let mut writer = FitsWriter::new();
    let mut header = Header::from_cards(vec![Card::new("OBJECT", Value::String("M27".into()), None)], Vec::new());
    if hdus > 1 {
        writer.add_empty_primary(&header).unwrap();
    }
    for i in 0..hdus.max(1) - usize::from(hdus > 1) {
        header = Header::from_cards(vec![Card::new("EXTNAME", Value::String(format!("SCI{i}")), None)], Vec::new());
        let options = WriteImageOptions { checksum, ..Default::default() };
        writer.add_image(&header, &PixelData::I16(vec![i as i16, 2, 3, 4, 5, 6]), &options).unwrap();
    }
    writer.finish().unwrap()
}

#[test]
fn checksums_are_kept_valid() {
    let bytes = written(true, 1);
    let d = doc(&bytes);
    assert!(d.verify_checksums().unwrap().is_empty());
    let mut edits = same(&d.editable_cards(0).unwrap());
    edits.push(CardEdit { keyword: "OBSERVER".into(), value: Some(Value::String("me".into())), comment: None, original: None });
    let (out, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert!(warnings.is_empty());
    let back = doc(&out);
    assert!(back.header(0).unwrap().get("CHECKSUM").is_some());
    assert!(back.verify_checksums().unwrap().is_empty(), "{:?}", back.verify_checksums());

    // Removed on request; added on request (data summed when no DATASUM).
    let removed = edit(&bytes, 0, &edits, &HeaderEditOptions { checksum: ChecksumPolicy::Remove }).unwrap().0;
    assert!(doc(&removed).header(0).unwrap().get("CHECKSUM").is_none());
    let plain = written(false, 1);
    let plain_edits = same(&doc(&plain).editable_cards(0).unwrap());
    let added = edit(&plain, 0, &plain_edits, &HeaderEditOptions { checksum: ChecksumPolicy::Always }).unwrap().0;
    let back = doc(&added);
    assert!(back.header(0).unwrap().get("DATASUM").is_some());
    assert!(back.verify_checksums().unwrap().is_empty());
}

#[test]
fn a_checksum_already_wrong_is_reported() {
    let mut bytes = written(true, 1);
    let at = bytes.len() - 2880; // corrupt one data byte
    bytes[at] ^= 0xff;
    let edits = same(&doc(&bytes).editable_cards(0).unwrap());
    let (_, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert!(warnings.iter().any(|w| w.code == "checksum_was_invalid"), "{warnings:?}");
}

#[test]
fn editing_one_hdu_of_several_leaves_the_others_alone() {
    let bytes = written(true, 4); // empty primary + 3 images
    let d = doc(&bytes);
    for index in [0, 2, 3] {
        let mut edits = same(&d.editable_cards(index).unwrap());
        edits.push(CardEdit { keyword: "NOTE".into(), value: Some(Value::String(format!("hdu {index}"))), comment: None, original: None });
        let (out, _) = edit(&bytes, index, &edits, &HeaderEditOptions::default()).unwrap();
        let back = doc(&out);
        assert_eq!(back.hdus().len(), 4);
        assert!(back.verify_checksums().unwrap().is_empty());
        for other in 0..4 {
            let note = back.header(other).unwrap().get_str("NOTE").map(str::to_string);
            assert_eq!(note, (other == index).then(|| format!("hdu {index}")), "HDU {other} after editing {index}");
            if other != 0 {
                assert_eq!(back.read_image(other, &ReadOptions::default()).unwrap().data,
                           d.read_image(other, &ReadOptions::default()).unwrap().data);
            }
        }
    }
}

#[test]
fn a_lazy_document_edits_the_same_and_reads_no_data_for_it() {
    let bytes = written(true, 1);
    let lazy = Document::open(bytes.clone(), &ParseOptions::default()).unwrap();
    let mut edits = same(&lazy.editable_cards(0).unwrap());
    edits[0].value = Some(Value::String("SCI-renamed".into()));
    let parts = lazy.edit_header(0, &edits, &HeaderEditOptions::default()).unwrap().parts;
    let memory = doc(&bytes).edit_header(0, &edits, &HeaderEditOptions::default()).unwrap().parts;
    assert_eq!(parts, memory);
}

fn fixture(rel: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../test/data/{}", env!("CARGO_MANIFEST_DIR"), rel)).unwrap()
}

#[test]
fn a_compressed_image_s_own_cards_are_editable_and_its_compression_locked() {
    let bytes = fixture("compressed/tiles/int16-blank.rice.fits.fz");
    let d = doc(&bytes);
    let cards = d.editable_cards(1).unwrap();
    let keys: Vec<&str> = cards.iter().map(|c| c.keyword.as_str()).collect();
    assert_eq!(keys, ["EXTNAME", "OBJECT", "FILTER", "HISTORY"], "Z*, TTYPE1 and the table's structure are locked");

    let mut edits = same(&cards);
    edits[1].value = Some(Value::String("M57, edited".into()));
    edits.push(CardEdit { keyword: "OBSERVER".into(), value: Some(Value::String("me".into())), comment: None, original: None });
    let (out, warnings) = edit(&bytes, 1, &edits, &HeaderEditOptions::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");

    let back = doc(&out);
    // The image header (reconstructed from the table's) carries the edit...
    let image = back.header(1).unwrap();
    assert_eq!(image.get_str("OBJECT"), Some("M57, edited"));
    assert_eq!(image.get_str("OBSERVER"), Some("me"));
    // ...the compression is untouched, the pixels identical, the table's checksum valid.
    let table = &back.hdus()[1].header;
    for key in ["ZIMAGE", "ZCMPTYPE", "ZTILE1", "ZNAME1", "ZVAL2", "TFORM1"] {
        assert_eq!(table.get(key), d.hdus()[1].header.get(key), "{key}");
    }
    // Bytes, not values: BLANK pixels are NaN, and NaN != NaN.
    assert_eq!(back.read_image(1, &ReadOptions::default()).unwrap().data.as_bytes(), d.read_image(1, &ReadOptions::default()).unwrap().data.as_bytes());
    assert!(back.verify_checksums().unwrap().is_empty(), "{:?}", back.verify_checksums());
}

#[test]
fn compression_keywords_are_refused() {
    let bytes = fixture("compressed/tiles/cube.rice.fits.fz");
    let d = doc(&bytes);
    let base = same(&d.editable_cards(1).unwrap());
    for (key, value) in [("ZCMPTYPE", Value::String("GZIP_1".into())), ("ZTILE1", Value::Int(8)), ("TTYPE1", Value::String("X".into())), ("ZHECKSUM", Value::String("x".into()))] {
        let mut edits = base.clone();
        edits.push(CardEdit { keyword: key.into(), value: Some(value), comment: None, original: None });
        let err = d.edit_header(1, &edits, &HeaderEditOptions::default()).unwrap_err();
        assert!(err.to_string().contains(key), "{key}: {err}");
    }
    // An ordinary keyword starting with Z is not a compression keyword.
    let mut edits = base.clone();
    edits.push(CardEdit { keyword: "ZEROPT".into(), value: Some(Value::Float(25.1)), comment: None, original: None });
    assert!(d.edit_header(1, &edits, &HeaderEditOptions::default()).is_ok());
}

#[test]
fn zhecksum_is_kept_while_nothing_changes_and_dropped_after_an_edit() {
    // A ZHECKSUM card in the spare room of the table header (as fpack -C
    // would write one); the table's own CHECKSUM no longer matches it.
    let mut bytes = fixture("compressed/tiles/int16-blank.rice.fits.fz");
    let header_start = 2880;
    let text = String::from_utf8_lossy(&bytes[header_start..header_start + 2880]).to_string();
    let end_line = (0..36).find(|i| text[i * 80..i * 80 + 3] == *"END").unwrap();
    let zhecksum = format!("{:<80}", "ZHECKSUM= 'AAAAAAAAAAAAAAAA'   / HDU checksum of the uncompressed image");
    let end = format!("{:<80}", "END");
    bytes[header_start + end_line * 80..header_start + end_line * 80 + 80].copy_from_slice(zhecksum.as_bytes());
    bytes[header_start + (end_line + 1) * 80..header_start + (end_line + 2) * 80].copy_from_slice(end.as_bytes());

    let d = doc(&bytes);
    let cards = d.editable_cards(1).unwrap();
    assert!(cards.iter().all(|c| c.keyword != "ZHECKSUM"));
    let options = HeaderEditOptions { checksum: ChecksumPolicy::Remove };
    let (kept, warnings) = edit(&bytes, 1, &same(&cards), &options).unwrap();
    assert!(warnings.iter().all(|w| w.code != "zhecksum_dropped"));
    assert!(doc(&kept).hdus()[1].header.get("ZHECKSUM").is_some());

    let mut edits = same(&cards);
    edits[1].value = Some(Value::String("changed".into()));
    let (out, warnings) = edit(&bytes, 1, &edits, &options).unwrap();
    assert!(warnings.iter().any(|w| w.code == "zhecksum_dropped"), "{warnings:?}");
    let back = doc(&out);
    assert!(back.hdus()[1].header.get("ZHECKSUM").is_none());
    // Bytes, not values: BLANK pixels are NaN, and NaN != NaN.
    assert_eq!(back.read_image(1, &ReadOptions::default()).unwrap().data.as_bytes(), d.read_image(1, &ReadOptions::default()).unwrap().data.as_bytes());
}

// ── XISF (phase 3) ───────────────────────────────────────────────────────────

fn xisf_xml(bytes: &[u8]) -> String {
    let n = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    String::from_utf8(bytes[16..16 + n].to_vec()).unwrap()
}

#[test]
fn xisf_unchanged_comes_back_identical() {
    let bytes = fixture("xisf/MasterDark480s2x2.xisf");
    let d = doc(&bytes);
    let cards = d.editable_cards(0).unwrap();
    assert!(cards.len() > 150, "{}", cards.len());
    assert!(cards.iter().all(|c| !["BITPIX", "NAXIS", "NAXIS1"].contains(&c.keyword.as_str())));
    let (out, warnings) = edit(&bytes, 0, &same(&cards), &HeaderEditOptions::default()).unwrap();
    assert!(out == bytes);
    assert!(warnings.is_empty());
}

#[test]
fn an_xisf_edit_that_fits_moves_no_data() {
    let bytes = fixture("xisf/MasterDark480s2x2.xisf");
    let d = doc(&bytes);
    let cards = d.editable_cards(0).unwrap();
    let mut edits = same(&cards);
    let at = cards.iter().position(|c| c.keyword == "IMAGETYP").unwrap();
    edits[at].value = Some(Value::String("Master Dark".into()));
    edits.push(CardEdit { keyword: "OBSERVER".into(), value: Some(Value::String("O'Brien & co <test>".into())), comment: Some("escaped \"properly\"".into()), original: None });
    edits.push(CardEdit { keyword: "HISTORY".into(), value: None, comment: Some("edited by fixi".into()), original: None });
    edits.remove(0);
    let (out, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(out.len(), bytes.len(), "the blocks stay where they were");
    assert_eq!(&out[24576..], &bytes[24576..]);

    let back = doc(&out);
    let header = back.header(0).unwrap();
    assert_eq!(header.get_str("IMAGETYP"), Some("Master Dark"));
    assert_eq!(header.get_str("OBSERVER"), Some("O'Brien & co <test>"));
    assert!(header.get(&cards[0].keyword).is_none() || cards[0].keyword == "HISTORY");
    let again = back.editable_cards(0).unwrap();
    assert_eq!(again.iter().find(|c| c.keyword == "OBSERVER").unwrap().comment.as_deref(), Some("escaped \"properly\""));
    assert_eq!(back.read_image(0, &ReadOptions::default()).unwrap().data, d.read_image(0, &ReadOptions::default()).unwrap().data);
    // Untouched keywords keep their exact text.
    let xml = xisf_xml(&out);
    assert!(xml.contains(r#"<FITSKeyword name="XPIXSZ" value="18" comment="Pixel size including binning, X-axis (um)"/>"#));
}

#[test]
fn a_growing_xisf_header_moves_every_block_by_whole_alignment_steps() {
    let bytes = fixture("xisf/MasterDark480s2x2.xisf");
    let d = doc(&bytes);
    let mut edits = same(&d.editable_cards(0).unwrap());
    for i in 0..60 {
        edits.push(CardEdit { keyword: format!("NOTE{i}"), value: Some(Value::String("x".repeat(40))), comment: Some("a long comment to take room".into()), original: None });
    }
    let (out, warnings) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    assert_eq!(warnings.iter().map(|w| w.code).collect::<Vec<_>>(), ["xisf_blocks_moved"]);
    let delta = out.len() - bytes.len();
    assert!(delta > 0 && delta % 4096 == 0, "{delta}");
    assert!(xisf_xml(&out).contains(&format!("attachment:{}:16777216", 24576 + delta)));
    assert!(xisf_xml(&out).contains(&format!("attachment:{}:160000", 16801792 + delta)));
    assert_eq!(&out[24576 + delta..], &bytes[24576..]);
    let back = doc(&out);
    assert_eq!(back.header(0).unwrap().get_str("NOTE59"), Some(&*"x".repeat(40)));
    assert_eq!(back.read_image(0, &ReadOptions::default()).unwrap().data, d.read_image(0, &ReadOptions::default()).unwrap().data);
}

#[test]
fn xisf_locked_keywords_are_refused_and_other_images_untouched() {
    use crate::xisf::tests::{build_xisf, ImageSpec};
    let a: Vec<u8> = (0u16..16).flat_map(|v| v.to_le_bytes()).collect();
    let b: Vec<u8> = (100u16..116).flat_map(|v| v.to_le_bytes()).collect();
    let mut first = ImageSpec::gray("4:4:1", "UInt16", &a);
    first.fits_keywords = &[("OBJECT", "'FIRST'", "first image"), ("NAXIS", "2", "")];
    let mut second = ImageSpec::gray("4:4:1", "UInt16", &b);
    second.fits_keywords = &[("OBJECT", "'SECOND'", "")];
    let bytes = build_xisf(&[first, second]);
    let d = doc(&bytes);

    let cards = d.editable_cards(1).unwrap();
    assert_eq!(cards.iter().map(|c| c.keyword.as_str()).collect::<Vec<_>>(), ["OBJECT"]);
    let mut edits = same(&cards);
    edits[0].value = Some(Value::String("SECOND, edited".into()));
    let (out, _) = edit(&bytes, 1, &edits, &HeaderEditOptions::default()).unwrap();
    let back = doc(&out);
    assert_eq!(back.header(1).unwrap().get_str("OBJECT"), Some("SECOND, edited"));
    assert_eq!(back.header(0).unwrap().get_str("OBJECT"), Some("FIRST"));
    assert_eq!(back.read_image(1, &ReadOptions::default()).unwrap().data, d.read_image(1, &ReadOptions::default()).unwrap().data);
    assert_eq!(back.read_image(0, &ReadOptions::default()).unwrap().data, d.read_image(0, &ReadOptions::default()).unwrap().data);

    // NAXIS is locked: not listed, kept, and refused when sent.
    let first_cards = d.editable_cards(0).unwrap();
    assert_eq!(first_cards.len(), 1);
    let mut bad = same(&first_cards);
    bad.push(CardEdit { keyword: "NAXIS".into(), value: Some(Value::Int(3)), comment: None, original: None });
    assert!(d.edit_header(0, &bad, &HeaderEditOptions::default()).is_err());
    let kept = edit(&bytes, 0, &same(&first_cards), &HeaderEditOptions::default()).unwrap().0;
    assert!(kept == bytes);
}

#[test]
fn an_xisf_image_without_keywords_gets_them() {
    use crate::xisf::tests::{build_xisf, ImageSpec};
    let raw: Vec<u8> = (0u16..4).flat_map(|v| v.to_le_bytes()).collect();
    let bytes = build_xisf(&[ImageSpec::gray("2:2:1", "UInt16", &raw)]);
    let d = doc(&bytes);
    assert!(d.editable_cards(0).unwrap().is_empty());
    let edits = [CardEdit { keyword: "OBJECT".into(), value: Some(Value::String("NEW".into())), comment: None, original: None }];
    let (out, _) = edit(&bytes, 0, &edits, &HeaderEditOptions::default()).unwrap();
    let back = doc(&out);
    assert_eq!(back.header(0).unwrap().get_str("OBJECT"), Some("NEW"));
    assert_eq!(back.read_image(0, &ReadOptions::default()).unwrap().data, d.read_image(0, &ReadOptions::default()).unwrap().data);
}

#[test]
fn every_fixture_comes_back_identical_when_nothing_changes() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "fits" || e == "fts" || e == "fz") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data"), &mut files);
    let mut checked = 0;
    for path in files {
        let bytes = std::fs::read(&path).unwrap();
        let Ok(d) = Document::from_bytes(bytes.clone(), &ParseOptions::default()) else { continue };
        // A checksum that is already wrong would be "repaired": not identical.
        if !d.verify_checksums().unwrap().is_empty() {
            continue;
        }
        for hdu in d.hdus() {
            let Ok(cards) = d.editable_cards(hdu.index) else { continue };
            let result = d.edit_header(hdu.index, &same(&cards), &HeaderEditOptions::default()).unwrap();
            assert!(assemble(&bytes, &result.parts) == bytes, "{} HDU {}", path.display(), hdu.index);
            checked += 1;
        }
    }
    assert!(checked > 20, "only {checked} HDUs checked");
}
