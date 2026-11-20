//! Native tests of the ABI: handles, ownership hand-over, JSON shapes.

use super::*;

fn open(bytes: &[u8], strict: bool) -> (i32, u32) {
    let ptr = fixi_alloc(bytes.len());
    // SAFETY: test-only; `ptr` holds `bytes.len()` writable bytes.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    let mut err = 0u32;
    let doc = fixi_doc_open(ptr, bytes.len(), u32::from(strict), &mut err);
    (doc, err)
}

fn take_buf(buf: i32) -> Json {
    assert!(buf > 0, "expected a buffer handle, got {buf}");
    // SAFETY: test-only; the buffer is alive until freed below.
    let bytes =
        unsafe { std::slice::from_raw_parts(fixi_buf_ptr(buf), fixi_buf_len(buf)) }.to_vec();
    assert_eq!(fixi_buf_free(buf), 0);
    serde_json::from_slice(&bytes).expect("valid JSON")
}

fn card(line: &str) -> Vec<u8> {
    let mut out = line.as_bytes().to_vec();
    out.resize(80, b' ');
    out
}

fn small_fits(extra: &[&str], values: &[i16]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(card("SIMPLE  =                    T"));
    out.extend(card("BITPIX  =                   16"));
    out.extend(card("NAXIS   =                    2"));
    out.extend(card(&format!("NAXIS1  = {:>20}", values.len())));
    out.extend(card("NAXIS2  =                    1"));
    for line in extra {
        out.extend(card(line));
    }
    out.extend(card("END"));
    out.resize(2880, b' ');
    for v in values {
        out.extend(v.to_be_bytes());
    }
    out.resize(5760, 0);
    out
}

#[test]
fn open_read_close_round_trip() {
    let (doc, err) = open(
        &small_fits(&["BLANK   =                   -1"], &[1, -1, 3, 4]),
        true,
    );
    assert!(doc > 0 && err == 0);

    let summary = take_buf(fixi_doc_summary(doc));
    assert_eq!(summary["hdus"][0]["kind"], "image");
    assert_eq!(summary["hdus"][0]["axes"], json!([4, 1]));
    assert_eq!(summary["warnings"], json!([]));
    assert!(summary.get("format").is_none());

    let mut err = 0u32;
    let img = fixi_doc_read_image(doc, 0, std::ptr::null(), 0, &mut err);
    assert!(img > 0 && err == 0);
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["bitpix"], -32);
    assert_eq!(meta["blankCount"], 1);
    assert_eq!(meta["dmin"], 1.0);
    assert_eq!(meta["header"]["FIXI_ORIG_BITPIX"], 16);
    assert_eq!(fixi_img_data_len(img), 4);
    // SAFETY: test-only; the image is alive.
    let data = unsafe { std::slice::from_raw_parts(fixi_img_data_ptr(img) as *const f32, 4) };
    assert!(data[1].is_nan() && data[3] == 4.0);

    assert_eq!(fixi_img_free(img), 0);
    assert_eq!(fixi_doc_close(doc), 0);
}

#[test]
fn stale_handles_are_errors_and_never_reused() {
    let (a, _) = open(&small_fits(&[], &[1, 2]), true);
    assert_eq!(fixi_doc_close(a), 0);
    assert_eq!(fixi_doc_close(a), ERR_INVALID_HANDLE, "double close");
    assert_eq!(fixi_doc_summary(a), ERR_INVALID_HANDLE, "use after close");
    let mut err = 0u32;
    assert_eq!(
        fixi_doc_read_image(a, 0, std::ptr::null(), 0, &mut err),
        ERR_INVALID_HANDLE
    );
    assert_eq!(take_buf(err as i32)["code"], "invalid_handle");

    let (b, _) = open(&small_fits(&[], &[1, 2]), true);
    assert!(b > a, "handles are not reused");
    let img = fixi_doc_read_image(b, 0, std::ptr::null(), 0, std::ptr::null_mut());
    assert_eq!(fixi_img_free(img), 0);
    assert_eq!(fixi_img_free(img), ERR_INVALID_HANDLE);
    assert!(fixi_img_data_ptr(img).is_null());
    assert_eq!(fixi_img_data_len(img), 0);
    assert_eq!(fixi_doc_close(b), 0);
    assert_eq!(fixi_buf_free(0), ERR_INVALID_HANDLE);
    assert_eq!(fixi_doc_close(-5), ERR_INVALID_HANDLE);
}

#[test]
fn errors_come_back_in_a_buffer() {
    let (doc, err) = open(b"not a fits file at all", true);
    assert_eq!(doc, ERR_FIXI);
    let error = take_buf(err as i32);
    assert_eq!(error["code"], "truncated");

    let (doc, _) = open(&small_fits(&["BLANK   = 'abc'"], &[1, 2]), true);
    let mut err = 0u32;
    assert_eq!(
        fixi_doc_read_image(doc, 0, std::ptr::null(), 0, &mut err),
        ERR_FIXI
    );
    let error = take_buf(err as i32);
    assert_eq!(error["code"], "invalid_keyword");
    assert!(error["message"].as_str().unwrap().contains("BLANK"));

    assert_eq!(
        fixi_doc_read_image(doc, 9, std::ptr::null(), 0, &mut err),
        ERR_FIXI
    );
    assert_eq!(take_buf(err as i32)["code"], "index_out_of_range");

    let opts = b"[1]";
    assert_eq!(
        fixi_doc_read_image(doc, 0, opts.as_ptr(), opts.len(), &mut err),
        ERR_INVALID_ARGUMENT
    );
    take_buf(err as i32);
    let opts = b"{}";
    let img = fixi_doc_read_image(doc, 0, opts.as_ptr(), opts.len(), std::ptr::null_mut());
    assert_eq!(img, ERR_FIXI, "strict: BLANK = 'abc' is an error");
    assert_eq!(fixi_doc_close(doc), 0);

    let (doc, _) = open(&small_fits(&["BLANK   = 'abc'"], &[1, 2]), false);
    let img = fixi_doc_read_image(doc, 0, std::ptr::null(), 0, std::ptr::null_mut());
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["warnings"][0]["code"], "invalid_blank");
    assert_eq!(meta["warnings"][0]["hdu"], 0);
    fixi_img_free(img);
    fixi_doc_close(doc);
}

#[test]
fn analysis_runs_on_image_data_in_place() {
    let (w, h) = (64usize, 64usize);
    let mut values = vec![100i16; w * h];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f64 - 32.3, y as f64 - 30.6);
            values[y * w + x] += (3000.0 * (-(dx * dx + dy * dy) / 8.0).exp()) as i16;
        }
    }
    let mut fits = small_fits(&[], &[]);
    fits.truncate(2880);
    let header = String::from_utf8(fits[..2880].to_vec()).unwrap();
    let header = header
        .replacen(
            "NAXIS1  =                    0",
            &format!("NAXIS1  = {:>20}", w),
            1,
        )
        .replacen(
            "NAXIS2  =                    1",
            &format!("NAXIS2  = {:>20}", h),
            1,
        );
    let mut fits = header.into_bytes();
    for v in &values {
        fits.extend(v.to_be_bytes());
    }
    fits.resize(fits.len() + (2880 - fits.len() % 2880) % 2880, 0);

    let (doc, _) = open(&fits, true);
    let img = fixi_doc_read_image(doc, 0, std::ptr::null(), 0, std::ptr::null_mut());
    let (ptr, len) = (fixi_img_data_ptr(img) as *const f32, fixi_img_data_len(img));

    let z = take_buf(fixi_zscale(
        ptr,
        len,
        w,
        h,
        0.25,
        600,
        120,
        std::ptr::null_mut(),
    ));
    assert_eq!(z["algorithm"], "fixi-zscale-wasm-v1");
    assert!(z["z1"].as_f64().unwrap() >= 100.0);

    let m = take_buf(fixi_star_metrics(
        ptr,
        len,
        w,
        h,
        5.0,
        3,
        0,
        8.0,
        0,
        std::ptr::null_mut(),
    ));
    assert_eq!(m["count"], 1);
    assert_eq!(m["rejectedNaN"], 0);
    assert_eq!(m["warnings"], json!([]));
    assert_eq!(m["algorithm"], "fixi-photometry-v2");

    let mut err = 0u32;
    assert_eq!(
        fixi_zscale(std::ptr::null(), 0, 1, 1, 0.25, 600, 120, &mut err),
        ERR_INVALID_ARGUMENT
    );
    take_buf(err as i32);
    fixi_img_free(img);
    fixi_doc_close(doc);
}

#[test]
fn star_metrics_json_never_has_bare_nan() {
    let nan = vec![f32::NAN; 32 * 32];
    let m = take_buf(fixi_star_metrics(
        nan.as_ptr(),
        nan.len(),
        32,
        32,
        5.0,
        3,
        0,
        0.0,
        0,
        std::ptr::null_mut(),
    ));
    assert_eq!(m["count"], 0);
    assert_eq!(m["background"], Json::Null);
    assert_eq!(m["hfr"]["median"], Json::Null);
    assert_eq!(m["warnings"][0]["code"], "too_few_finite_pixels");
}

fn read_with(doc: i32, opts: &str) -> Result<i32, Json> {
    let mut err = 0u32;
    let img = fixi_doc_read_image(doc, 0, opts.as_ptr(), opts.len(), &mut err);
    if img > 0 {
        Ok(img)
    } else {
        Err(take_buf(err as i32))
    }
}

#[test]
fn output_option_selects_the_pixel_type() {
    let values: Vec<i16> = vec![i16::MIN, -1, 0, i16::MAX];
    let (doc, _) = open(&small_fits(&["BZERO   =                32768"], &values), true);

    // Default and explicit f32: unchanged metadata shape, no scaling key.
    for opts in ["", "{}", r#"{"output":"f32"}"#] {
        let img = read_with(doc, opts).unwrap();
        let meta = take_buf(fixi_img_meta(img));
        assert_eq!(meta["dtype"], "float32");
        assert_eq!(fixi_img_dtype(img), 9);
        assert_eq!(meta["bitpix"], -32);
        assert!(meta.get("scaling").is_none());
        assert_eq!(fixi_img_data_bytes(img), 16);
        fixi_img_free(img);
    }

    let img = read_with(doc, r#"{"output":"f64"}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["dtype"], "float64");
    assert_eq!(meta["bitpix"], -64);
    assert!(meta["header"].get("BZERO").is_none());
    assert_eq!(fixi_img_data_bytes(img), 32);
    // SAFETY: test-only; the image is alive.
    let data = unsafe { std::slice::from_raw_parts(fixi_img_data_ptr(img) as *const f64, 4) };
    assert_eq!(data, &[0.0, 32767.0, 32768.0, 65535.0]);
    let z = take_buf(fixi_zscale_f64(data.as_ptr(), 4, 4, 1, 0.25, 600, 120, std::ptr::null_mut()));
    assert_eq!(z["algorithm"], "fixi-zscale-wasm-v1");
    fixi_img_free(img);

    let img = read_with(doc, r#"{"output":"native"}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["dtype"], "uint16");
    assert_eq!(fixi_img_dtype(img), 4);
    assert_eq!(meta["bitpix"], 16);
    assert_eq!(meta["scaling"], Json::Null);
    assert_eq!(meta["header"]["BZERO"], 32768);
    // SAFETY: test-only; the image is alive.
    let data = unsafe { std::slice::from_raw_parts(fixi_img_data_ptr(img) as *const u16, 4) };
    assert_eq!(data, &[0, 32767, 32768, 65535]);
    fixi_img_free(img);

    for bad in [r#"{"output":"f16"}"#, r#"{"output":3}"#, "[]"] {
        assert_eq!(read_with(doc, bad).unwrap_err()["code"], "invalid_argument", "{bad}");
    }
    fixi_doc_close(doc);

    // Native with scaling left to apply.
    let (doc, _) = open(&small_fits(&["BZERO   =                  0.5", "BLANK   =                   -1"], &values), true);
    let img = read_with(doc, r#"{"output":"native"}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["dtype"], "int16");
    assert_eq!(meta["scaling"], json!({ "bzero": 0.5, "bscale": 1.0, "blank": -1 }));
    assert_eq!(meta["blankCount"], 1);
    fixi_img_free(img);
    fixi_doc_close(doc);
}

#[test]
fn region_stride_and_thumbnail_options() {
    // 4 x 1 image: 1 2 3 4.
    let (doc, _) = open(&small_fits(&[], &[1, 2, 3, 4]), true);
    let pixels = |img: i32| {
        let n = fixi_img_data_len(img);
        // SAFETY: test-only; the image is alive.
        unsafe { std::slice::from_raw_parts(fixi_img_data_ptr(img) as *const f32, n) }.to_vec()
    };
    let img = read_with(doc, r#"{"region":{"start":[1,0],"end":[null,1]}}"#).unwrap();
    assert_eq!(pixels(img), vec![2.0, 3.0, 4.0]);
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["axes"], json!([3, 1]));
    assert_eq!(meta["header"]["NAXIS1"], 3);
    assert_eq!(meta["header"]["LTV1"], -1.0);
    fixi_img_free(img);

    let img = read_with(doc, r#"{"stride":[2],"output":"f64"}"#).unwrap();
    assert_eq!(take_buf(fixi_img_meta(img))["dtype"], "float64");
    assert_eq!(fixi_img_data_len(img), 2);
    fixi_img_free(img);

    let img = read_with(doc, r#"{"thumbnail":2}"#).unwrap();
    assert_eq!(pixels(img), vec![1.0, 3.0]);
    fixi_img_free(img);

    for bad in [
        r#"{"region":{"start":[0],"end":[9]}}"#,
        r#"{"region":{"start":[2],"end":[2]}}"#,
        r#"{"region":[0,1]}"#,
        r#"{"stride":[0]}"#,
        r#"{"stride":[-1]}"#,
        r#"{"thumbnail":0}"#,
        r#"{"thumbnail":2,"stride":[2]}"#,
    ] {
        let code = read_with(doc, bad).unwrap_err()["code"].clone();
        assert!(code == "invalid_argument", "{bad}: {code}");
    }
    fixi_doc_close(doc);
}


#[test]
fn debayer_options_and_cfa_metadata() {
    // One row of an RGGB mosaic: R G R G.
    let (doc, _) = open(&small_fits(&["BAYERPAT= 'RGGB    '", "ROWORDER= 'TOP-DOWN'"], &[10, 20, 10, 20]), true);

    let img = read_with(doc, "{}").unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["cfa"]["pattern"], "RGGB");
    assert_eq!(meta["cfa"]["effective"], "RGGB");
    assert_eq!(meta["cfa"]["xOffset"], 0);
    assert_eq!(meta["cfa"]["rowOrder"], "TOP-DOWN");
    assert_eq!(meta["cfa"]["source"], "header");
    assert!(meta.get("color").is_none());
    assert_eq!(meta["axes"], json!([4, 1]));
    fixi_img_free(img);

    for opts in [r#"{"debayer":"none"}"#, r#"{"debayer":null}"#] {
        let img = read_with(doc, opts).unwrap();
        assert!(take_buf(fixi_img_meta(img)).get("color").is_none());
        fixi_img_free(img);
    }

    let img = read_with(doc, r#"{"debayer":"bilinear"}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["color"], "rgb");
    assert_eq!(meta["naxis"], 3);
    assert_eq!(meta["axes"], json!([4, 1, 3]));
    assert_eq!(meta["header"]["NAXIS3"], 3);
    assert_eq!(meta["header"]["FIXI_DEBAYER"], "BILINEAR");
    assert_eq!(fixi_img_data_len(img), 12);
    // SAFETY: test-only; the image is alive.
    let data = unsafe { std::slice::from_raw_parts(fixi_img_data_ptr(img) as *const f32, 12) };
    assert_eq!(&data[..4], &[10.0; 4]);
    assert_eq!(&data[4..8], &[20.0; 4]);
    assert!(data[8..].iter().all(|v| v.is_nan()), "no blue pixel on this row");
    fixi_img_free(img);

    let img = read_with(doc, r#"{"debayer":"bilinear","cfaPattern":"grbg"}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert_eq!(meta["cfa"]["source"], "override");
    assert_eq!(meta["header"]["FIXI_CFA"], "GRBG");
    fixi_img_free(img);

    for bad in [
        r#"{"debayer":"vng"}"#,
        r#"{"debayer":1}"#,
        r#"{"cfaPattern":"CYGM"}"#,
        r#"{"debayer":"bilinear","output":"native"}"#,
        r#"{"debayer":"bilinear","stride":[2,1]}"#,
        r#"{"debayer":"superpixel","thumbnail":64}"#,
        r#"{"debayer":"superpixel"}"#,
    ] {
        assert_eq!(read_with(doc, bad).unwrap_err()["code"], "invalid_argument", "{bad}");
    }
    fixi_doc_close(doc);
}

#[test]
fn combine_rgb_option() {
    let (doc, _) = open(&small_fits(&[], &[1, 2, 3, 4]), true);
    // Not an RGB XISF image: read as usual, no colour.
    let img = read_with(doc, r#"{"combineRgb":true}"#).unwrap();
    let meta = take_buf(fixi_img_meta(img));
    assert!(meta.get("color").is_none());
    assert_eq!(meta["axes"], json!([4, 1]));
    fixi_img_free(img);
    assert!(read_with(doc, r#"{"combineRgb":false}"#).is_ok());
    assert_eq!(read_with(doc, r#"{"combineRgb":"yes"}"#).unwrap_err()["code"], "invalid_argument");
    fixi_doc_close(doc);
}

#[test]
fn editable_cards_and_edit_header() {
    let (doc, _) = open(&small_fits(&["OBJECT  = 'M27     '           / target", "BZERO   =                32768"], &[1, 2]), true);
    let cards = take_buf(crate::edits::fixi_doc_editable_cards(doc, 0, std::ptr::null_mut()));
    assert_eq!(cards["cards"][0]["keyword"], "OBJECT");
    assert_eq!(cards["cards"][0]["position"], 0);
    assert_eq!(cards["cards"].as_array().unwrap().len(), 1, "BZERO is locked");

    let edit = |json: &str| {
        let mut err = 0u32;
        let blob = crate::edits::fixi_doc_edit_header(doc, 0, json.as_ptr(), json.len(), &mut err);
        if blob > 0 { Ok(blob) } else { Err(take_buf(err as i32)) }
    };
    let blob = edit(r#"{"cards":[{"keyword":"OBJECT","value":"M31","valueType":"string","comment":"target","original":0},
                                 {"keyword":"EXPTIME","value":60,"valueType":"real"},
                                 {"keyword":"HISTORY","value":null,"comment":"edited"}]}"#).unwrap();
    let meta = take_buf(fixi_blob_meta(blob));
    assert_eq!(meta["parts"][0], json!({"header": true}));
    assert_eq!(meta["parts"][1]["start"], 2880);
    assert_eq!(meta["length"], 5760);
    assert_eq!(fixi_blob_data_bytes(blob), 2880);
    let keys: Vec<&str> = meta["cards"].as_array().unwrap().iter().map(|c| c["keyword"].as_str().unwrap()).collect();
    assert!(keys.ends_with(&["OBJECT", "BZERO", "EXPTIME", "HISTORY"]), "{keys:?}");
    assert_eq!(fixi_blob_free(blob), 0);

    for bad in [r#"{"cards":[{"keyword":"BITPIX","value":8}]}"#, r#"{"cards":"x"}"#, r#"{"cards":[],"checksum":"maybe"}"#,
                r#"{"cards":[{"keyword":"N","value":"x","valueType":"integer"}]}"#] {
        assert_eq!(edit(bad).unwrap_err()["code"], "invalid_argument", "{bad}");
    }
    fixi_doc_close(doc);
}
