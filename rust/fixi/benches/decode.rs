//! Native decode benchmark (spec 9): synthetic 4096x4096 images through the
//! public API. `cargo bench -p fixi`. The WASM numbers that matter for the
//! browser come from `npm run bench` (test/bench/decode.bench.js).

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use fixi::{Document, ParseOptions, ReadOptions};

const N: usize = 4096;

fn card(text: &str) -> String {
    format!("{:<80}", text)
}

fn kv(key: &str, value: &str) -> String {
    card(&format!("{:<8}= {:>20}", key, value))
}

fn fits(bitpix: i32, extra: &[(&str, &str)]) -> Vec<u8> {
    let mut header: String = [
        kv("SIMPLE", "T"),
        kv("BITPIX", &bitpix.to_string()),
        kv("NAXIS", "2"),
        kv("NAXIS1", &N.to_string()),
        kv("NAXIS2", &N.to_string()),
    ]
    .concat();
    for (k, v) in extra {
        header.push_str(&kv(k, v));
    }
    header.push_str(&card("END"));
    while !header.len().is_multiple_of(2880) {
        header.push(' ');
    }
    let mut out = header.into_bytes();
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    for i in 0..N * N {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        match bitpix {
            16 => out.extend(((x % 4000) as i16 - 31000).to_be_bytes()),
            32 => out.extend((x as i32).to_be_bytes()),
            -32 => out.extend(
                if i % 9973 == 0 {
                    f32::NAN
                } else {
                    (x % 100_000) as f32 / 7.0
                }
                .to_be_bytes(),
            ),
            _ => out.extend(((x % 100_000) as f64 / 7.0).to_be_bytes()),
        }
    }
    while !out.len().is_multiple_of(2880) {
        out.push(0);
    }
    out
}

fn decode(c: &mut Criterion) {
    let cases: [(&str, Vec<u8>); 5] = [
        (
            "bitpix16_bzero32768",
            fits(16, &[("BZERO", "32768"), ("BSCALE", "1")]),
        ),
        (
            "bitpix16_bscale0.5",
            fits(16, &[("BZERO", "100"), ("BSCALE", "0.5")]),
        ),
        ("bitpix32", fits(32, &[])),
        ("bitpix-32", fits(-32, &[])),
        ("bitpix-64", fits(-64, &[])),
    ];
    let mut group = c.benchmark_group("decode_4096x4096");
    group.throughput(Throughput::Elements((N * N) as u64));
    group.sample_size(20);
    for (name, bytes) in cases {
        let doc = Document::from_bytes(bytes, &ParseOptions::default()).expect("synthetic FITS");
        group.bench_function(name, |b| {
            b.iter(|| doc.read_image(0, &ReadOptions::default()).expect("decode"))
        });
    }
    group.finish();
}

criterion_group!(benches, decode);
criterion_main!(benches);
