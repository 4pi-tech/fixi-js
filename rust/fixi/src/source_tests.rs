//! Lazy sources (spec 7, part 2): a document opened from a source answers
//! exactly like one held in memory, reading only what each operation needs.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::source::{ByteSource, FileSource, Prefetched};
use crate::table::{ColumnReadOptions, ColumnRef};
use crate::{Document, Error, OutputType, ParseOptions, ReadOptions, Region};

fn data_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test/data")
}

fn fixtures() -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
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
    walk(&data_dir(), &mut out);
    out.sort();
    out
}

/// A source that counts the bytes read through it.
struct Counting {
    inner: Vec<u8>,
    read: Arc<AtomicUsize>,
}

impl ByteSource for Counting {
    fn len(&self) -> u64 {
        self.inner.len() as u64
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.read.fetch_add(buf.len(), Ordering::Relaxed);
        self.inner.read_at(offset, buf)
    }
}

fn counting(path: &std::path::Path) -> (Document, Arc<AtomicUsize>) {
    let read = Arc::new(AtomicUsize::new(0));
    let source = Counting {
        inner: std::fs::read(path).unwrap(),
        read: read.clone(),
    };
    (Document::open(source, &ParseOptions::default()).unwrap(), read)
}

/// The reads every test compares: full images in every output type,
/// regions, strides, thumbnails, headers, tables, checksums.
fn compare(memory: &Document, lazy: &Document, what: &str) {
    assert_eq!(lazy.hdus(), memory.hdus(), "{what}: HDUs");
    assert_eq!(lazy.warnings(), memory.warnings(), "{what}: warnings");
    assert_eq!(
        lazy.verify_checksums().unwrap(),
        memory.verify_checksums().unwrap(),
        "{what}: checksums"
    );
    for hdu in memory.hdus() {
        let i = hdu.index;
        let at = format!("{what} HDU {i}");
        assert_eq!(lazy.header(i).ok(), memory.header(i).ok(), "{at}: header");
        for output in [OutputType::F32, OutputType::F64, OutputType::Native] {
            let options = ReadOptions::output(output);
            let (a, b) = (lazy.read_image(i, &options), memory.read_image(i, &options));
            assert_eq!(format!("{:?}", a), format!("{:?}", b), "{at}: {output:?}");
        }
        if hdu.shape.len() >= 2 && hdu.shape[0] > 3 && hdu.shape[1] > 3 {
            let (w, h) = (hdu.shape[0], hdu.shape[1]);
            let mut end = vec![usize::MAX; hdu.shape.len()];
            end[0] = w / 2 + 1;
            end[1] = h - 1;
            let mut start = vec![0; hdu.shape.len()];
            start[0] = 1;
            start[1] = h / 3;
            let region = Region::new(start, end);
            for stride in [vec![1, 1], vec![3, 2]] {
                let options = ReadOptions::output(OutputType::Native)
                    .with_region(region.clone())
                    .with_stride(stride.clone());
                let (a, b) = (lazy.read_image(i, &options), memory.read_image(i, &options));
                assert_eq!(format!("{:?}", a), format!("{:?}", b), "{at}: region, stride {stride:?}");
            }
            let (a, b) = (lazy.read_thumbnail(i, 16), memory.read_thumbnail(i, 16));
            assert_eq!(format!("{:?}", a), format!("{:?}", b), "{at}: thumbnail");
        }
        match (lazy.read_table(i), memory.read_table(i)) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a.columns, b.columns, "{at}: columns");
                for c in 1..=b.columns.len() {
                    let opts = ColumnReadOptions::default();
                    let x = a.column(ColumnRef::Index(c), 0..a.nrows, &opts);
                    let y = b.column(ColumnRef::Index(c), 0..b.nrows, &opts);
                    assert_eq!(format!("{:?}", x), format!("{:?}", y), "{at}: column {c}");
                }
            }
            (a, b) => assert_eq!(a.err().map(|e| e.to_string()), b.err().map(|e| e.to_string()), "{at}: table"),
        }
    }
}

#[test]
fn file_source_reads_like_memory_on_every_fixture() {
    for path in fixtures() {
        let memory = Document::from_bytes(std::fs::read(&path).unwrap(), &ParseOptions::default()).unwrap();
        let lazy = Document::open(FileSource::open(&path).unwrap(), &ParseOptions::default()).unwrap();
        assert!(lazy.is_lazy() || path.extension().is_some_and(|e| e == "xisf"));
        compare(&memory, &lazy, &path.display().to_string());
    }
}

/// Runs `op` the way the WASM binding does: on a "bytes not loaded" error,
/// supply every missing range and try again. Returns the result and the
/// number of rounds.
fn with_prefetch<T>(
    bytes: &[u8],
    source: &Prefetched,
    mut op: impl FnMut() -> Result<T, Error>,
) -> (Result<T, Error>, usize) {
    for round in 1..=1000 {
        let result = op();
        let missing = source.take_missing();
        if result.is_ok() || missing.is_empty() {
            return (result, round);
        }
        for (s, e) in missing {
            source.supply(s, &bytes[s as usize..e as usize]);
        }
    }
    panic!("no progress after 1000 rounds");
}

/// A shared `Prefetched` the document and the driver both see.
struct Shared(Arc<Prefetched>);

impl ByteSource for Shared {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.0.read_at(offset, buf)
    }
    fn prepare(&self, ranges: &[(u64, u64)]) -> Result<(), Error> {
        self.0.prepare(ranges)
    }
}

#[test]
fn prefetch_protocol_reads_like_memory_in_few_rounds() {
    for path in fixtures() {
        let bytes = std::fs::read(&path).unwrap();
        let what = path.display().to_string();
        let memory = Document::from_bytes(bytes.clone(), &ParseOptions::default()).unwrap();
        let source = Arc::new(Prefetched::new(bytes.len() as u64));
        let (doc, rounds) = with_prefetch(&bytes, &source, || {
            Document::open(Shared(source.clone()), &ParseOptions::default())
        });
        let doc = doc.unwrap();
        // About one round per HDU header (data units are skipped).
        assert!(rounds <= memory.hdus().len() + 2, "{what}: {rounds} rounds to open");
        for hdu in memory.hdus() {
            source.clear();
            let options = ReadOptions::output(OutputType::Native);
            let (a, rounds) = with_prefetch(&bytes, &source, || doc.read_image(hdu.index, &options));
            // Every byte of a read is announced at once: one round to fetch,
            // one to decode.
            assert!(rounds <= 2, "{what} HDU {}: {rounds} rounds", hdu.index);
            let b = memory.read_image(hdu.index, &options);
            assert_eq!(format!("{:?}", a), format!("{:?}", b), "{what} HDU {}", hdu.index);
        }
        if !doc.is_lazy() {
            continue;
        }
        source.clear();
        let (sums, rounds) = with_prefetch(&bytes, &source, || doc.verify_checksums());
        assert_eq!(sums.unwrap(), memory.verify_checksums().unwrap(), "{what}");
        assert!(rounds < 2 + 2 * memory.hdus().len() + bytes.len() / (4 << 20) * 2, "{what}: {rounds}");
    }
}

#[test]
fn reads_touch_only_what_they_need() {
    // A 1 MB uncompressed image (WEO M57 crop, 2.1 MB file, 16-bit).
    let path = data_dir().join("fits/WEO-M57-Ha-raw-crop.fits");
    let total = std::fs::metadata(&path).unwrap().len() as usize;
    let (doc, read) = counting(&path);
    let opened = read.load(Ordering::Relaxed);
    assert!(opened <= 4 * 2880, "opening read {opened} bytes");
    let hdu = doc.hdus()[0].clone();
    let (w, bytes_per_pixel) = (hdu.shape[0], 2);
    read.store(0, Ordering::Relaxed);
    let region = Region::new(vec![100, 200], vec![164, 264]);
    let image = doc.read_image(0, &ReadOptions::default().with_region(region)).unwrap();
    assert_eq!(image.shape, vec![64, 64]);
    let n = read.load(Ordering::Relaxed);
    // 64 rows of 64 pixels: only those bytes.
    assert_eq!(n, 64 * 64 * bytes_per_pixel, "64 x 64 region read {n} bytes of {total}");
    read.store(0, Ordering::Relaxed);
    doc.read_thumbnail(0, 32).unwrap();
    let n = read.load(Ordering::Relaxed);
    assert!(n < total / 4, "thumbnail read {n} of {total} bytes");
    // Whole rows for a full-width box: one contiguous read.
    read.store(0, Ordering::Relaxed);
    doc.read_image(0, &ReadOptions::default().with_region(Region::rows(10, 20))).unwrap();
    assert_eq!(read.load(Ordering::Relaxed), 10 * w * bytes_per_pixel);

    // A tile-compressed image: its own data unit, not the rest of the file.
    let path = data_dir().join("compressed/tiles/cube.rice.fits.fz");
    let (doc, read) = counting(&path);
    read.store(0, Ordering::Relaxed);
    doc.read_image(1, &ReadOptions::default().with_region(Region::plane(2))).unwrap();
    let hdu = &doc.hdus()[1];
    assert_eq!(read.load(Ordering::Relaxed), hdu.data_len);

    // Tables: read once, then kept.
    let path = data_dir().join("tables/events.fits");
    let (doc, read) = counting(&path);
    read.store(0, Ordering::Relaxed);
    let n = doc.read_table(1).unwrap().nrows;
    assert_eq!(n, 5000);
    let first = read.load(Ordering::Relaxed);
    assert_eq!(first, doc.hdus()[1].data_len);
    doc.read_table(1).unwrap();
    assert_eq!(read.load(Ordering::Relaxed), first, "second read_table re-read the data");
    assert!(matches!(doc.read_table(0), Err(Error::NotATable { hdu: 0 })));
}

#[test]
fn source_errors_surface_as_errors() {
    struct Broken(u64);
    impl ByteSource for Broken {
        fn len(&self) -> u64 {
            self.0
        }
        fn read_at(&self, offset: u64, _buf: &mut [u8]) -> Result<(), Error> {
            if offset == 0 {
                // A valid primary header, then nothing.
                return Err(Error::Source { reason: "disk on fire".into() });
            }
            unreachable!()
        }
    }
    let err = Document::open(Broken(5760), &ParseOptions::default()).unwrap_err();
    assert_eq!(err.code(), "source");
    assert!(err.to_string().contains("disk on fire"));
    // Truncated files are reported as before.
    let bytes = std::fs::read(data_dir().join("fits/blank-i16.fits")).unwrap();
    let cut = bytes[..bytes.len() - 2880].to_vec();
    let a = Document::open(cut.clone(), &ParseOptions::default()).unwrap_err();
    let b = Document::from_bytes(cut, &ParseOptions::default()).unwrap_err();
    assert_eq!(a.to_string(), b.to_string());
    // Prefetched: reads past the end are errors, not missing ranges.
    let p = Prefetched::new(10);
    assert!(p.read_at(8, &mut [0u8; 4]).is_err());
    assert!(p.take_missing().is_empty());
    p.supply(0, &[1, 2, 3]);
    p.supply(3, &[4, 5]);
    p.supply(8, &[9, 10]);
    let mut buf = [0u8; 5];
    p.read_at(0, &mut buf).unwrap();
    assert_eq!(buf, [1, 2, 3, 4, 5]);
    assert!(p.read_at(4, &mut [0u8; 5]).is_err());
    assert_eq!(p.take_missing(), vec![(5, 8)]);
    assert_eq!(p.held(), 7);
}
