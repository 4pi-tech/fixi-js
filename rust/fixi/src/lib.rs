//! Pure Rust reader for FITS and XISF images, with zscale and star metrics.
//!
//! [`Document`] parses a file once and decodes images on demand. There is no
//! global state, no JSON and only safe Rust here; the WASM binding (`fixi-wasm`)
//! owns all of that.
//!
//! Features: `xisf` (default), `analysis` (default), `serde`.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "analysis")]
pub mod analysis;
#[cfg(feature = "xisf")]
mod compression;
pub mod cfa;
mod document;
pub mod edit;
mod error;
mod fits;
mod hdu;
mod header;
mod image;
mod pixels;
mod region;
pub mod source;
pub mod table;
pub mod write;
#[cfg(feature = "xisf")]
mod xisf;

#[cfg(feature = "analysis")]
pub use analysis::{
    star_metrics, star_metrics_f64, zscale, zscale_f64, StarMetrics, StarMetricsOptions, ZscaleOptions, ZscaleResult,
};
pub use cfa::{Cfa, CfaPattern, CfaSource, Channel, Debayer};
pub use edit::{
    is_compression_keyword, is_locked_keyword, is_managed_keyword, CardEdit, ChecksumPolicy, EditableCard, HeaderEditOptions, HeaderEditResult, Part,
};
pub use document::{is_xisf, Compliance, Document, Format, ParseOptions};
pub use error::{Error, Warning};
pub use hdu::{Compression, Hdu, HduKind};
pub use header::{is_standard_keyword, Card, CardKind, Header, Value};
pub use image::{Image, OutputType, PixelData, ReadOptions, Scaling};
pub use region::Region;
pub use source::{ByteSource, Prefetched};
#[cfg(not(target_arch = "wasm32"))]
pub use source::FileSource;
pub use write::{FitsWriter, WriteImageOptions};
pub use table::{
    bin_events, BinOptions, BinnedImage, ColumnData, ColumnInfo, ColumnReadOptions, ColumnRef,
    Filter, Table, TableKind,
};

/// Version of this crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) const FITS_BLOCK_SIZE: usize = 2880;
pub(crate) const FITS_CARD_SIZE: usize = 80;
pub(crate) const VALID_BITPIX: [i32; 6] = [8, 16, 32, 64, -32, -64];

#[cfg(test)]
mod partial_tests;
#[cfg(test)]
mod robustness;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod header_tests;
#[cfg(test)]
mod write_tests;
#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod cfa_tests;
#[cfg(test)]
mod color_tests;
#[cfg(test)]
mod edit_tests;
