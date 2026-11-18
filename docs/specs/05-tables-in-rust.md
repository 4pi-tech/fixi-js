# Spec 5 — Tables in Rust, and remove `new Function`

## Context

FITS tables are handled entirely in TypeScript (`src/fits-table.ts`,
~940 lines):

- A second FITS header parser duplicates the Rust one (see spec 4).
- Column support is partial: `columnReadExpression` handles
  `L X B I J K E D A`; `C`, `M`, `P`, `Q` (variable-length arrays),
  `TDIMn`, `TNULLn`, unsigned conventions are not handled.
- ASCII `TABLE` extensions are not supported.
- **Security / CSP issue**: `compileFilter` builds JavaScript source
  from the user's filter string and runs it with `new Function(…)`.
  Only identifiers are whitelisted; operators and brackets pass
  through, so obfuscated JS without identifiers (e.g. `[]`/`!`/`+`
  constructs) can execute arbitrary code if the filter string comes from
  a URL parameter or shared link. It also breaks under a Content
  Security Policy without `'unsafe-eval'` — which the planned installable
  offline browser apps (PWAs) should have.

`fitsio` offers typed column reading, cell reading and row-to-struct
mapping; tables are a strength of cfitsio.

Prerequisites: spec 6, and the heap reader from spec 1 (`fits/heap.rs`).

## Goal

1. Tables are parsed and read in the Rust library.
2. JS9's event binning (X/Y columns → 2-D histogram, with filter) runs in
   Rust.
3. Filters are parsed by a real expression parser, no code generation.
4. `fits-table.ts` shrinks to a thin adapter, its header parser is
   deleted.

## Rust API

```rust
pub struct Table { pub nrows: usize, pub columns: Vec<ColumnInfo>, /* … */ }

pub struct ColumnInfo {
    pub name: String, pub index: usize,
    pub tform: String, pub code: TypeCode, pub repeat: usize,
    pub dims: Option<Vec<usize>>,          // TDIMn
    pub unit: Option<String>,
    pub tscal: f64, pub tzero: f64,
    pub tnull: Option<i64>,
    pub variable_length: bool,             // P / Q
}

pub enum ColumnData {                       // one value per row (repeat = 1) or flattened (repeat > 1)
    Bool(Vec<Option<bool>>), Bit(Vec<u8>),
    U8(Vec<u8>), I16(Vec<i16>), U16(Vec<u16>), I32(Vec<i32>), U32(Vec<u32>),
    I64(Vec<i64>), U64(Vec<u64>), F32(Vec<f32>), F64(Vec<f64>),
    C32(Vec<(f32,f32)>), C64(Vec<(f64,f64)>),
    Str(Vec<String>),
    VarLen(Vec<ColumnData>),                // one entry per row
}

impl Document {
    pub fn read_table(&self, hdu: usize) -> Result<Table, Error>;
}
impl Table {
    pub fn column(&self, name_or_index: ColumnRef, rows: Range<usize>, opts: &ColumnReadOptions) -> Result<ColumnData, Error>;
    pub fn cell(&self, col: ColumnRef, row: usize) -> Result<ColumnData, Error>;
}
pub struct ColumnReadOptions { pub apply_scaling: bool }   // TSCAL/TZERO; TNULL → NaN for floats output, None/sentinel otherwise
```

- `BINTABLE` type codes: `L X B I J K A E D C M P Q`, repeat counts,
  `TDIMn`, unsigned conventions via `TZEROn` (as in spec 3).
- ASCII `TABLE`: `TBCOLn`, `TFORMn` (`Aw`, `Iw`, `Fw.d`, `Ew.d`, `Dw.d`),
  `TNULLn` as string.
- Column name lookup case-insensitive; duplicate names → warning, first
  wins.

## Binning (port of `extractTableImage`)

```rust
pub struct BinOptions {
    pub x: String, pub y: String,            // default: "X"/"Y", same picking rules as pickXYColumns
    pub bin: f64,                            // bin factor
    pub dims: Option<(usize, usize)>,        // output size
    pub center: Option<(f64, f64)>,
    pub filter: Option<String>,
}
pub fn bin_events(table: &Table, opts: &BinOptions) -> Result<BinnedImage, Error>;
```

- Reproduce **exactly** the current TS behaviour: same column picking,
  same range computation (`computeColumnRange`), same bin edges, same
  output header including the WCS copy (`copyWcs`) and the cards set by
  `setCard`. Port the logic line by line, then refactor.
- Output `Int32` image as today.

## Filter language

Write a small recursive-descent parser (no `eval`, no dependency needed)
for the subset currently accepted:

- Literals: integers, reals with exponent, `true`, `false`.
- Column names (case-insensitive lookup).
- Operators: `+ - * / %`, unary `-` and `!`, comparisons
  `< <= > >= == !=` and single `=` as equality (check whether JS9
  filters use `=` for equality and keep that), `&&`, `||`, parentheses.
- Range shorthand: `col=lo:hi`, `col=lo:`, `col=:hi` (as
  `normalizeRangeFilter` does).
- Functions: `abs acos asin atan atan2 ceil cos exp floor log log10 max
  min pow round sin sqrt tan trunc`.
- Evaluate on f64. Compile once to a small AST, evaluate per row.
- Unknown column or function → `Error::InvalidArgument` naming it.
- Collect real filters used in JS9 docs/tests and add them as test cases
  to make sure nothing regresses.

## TypeScript

- `fits-table.ts` reduced to calling the WASM binning and table APIs.
- Delete `parseFitsHdus`, `parseCardValue`, `compileFilter`, and every
  use of `new Function` / `eval` in `src/`. Add a test that greps `dist/
  fixi.js` for `new Function` and fails if found.
- New public API: `Fixi.readTable(source, hdu)` → `{ nrows, columns }`
  and `Fixi.readColumn(source, hdu, column, { start, end })` → typed
  array (or array of strings / arrays for strings and VLA columns).

## Tests

- Port every existing table test (`test/suites/table-suite.js`) unchanged
  → must pass.
- Golden test: for each table fixture and each filter in a list, binned
  image from the new Rust path == binned image from the old TS path
  (record old outputs before deleting the TS code).
- Filter parser: precedence, ranges, malicious inputs (JSFuck-like
  strings, very long inputs, deep nesting → depth limit error, no stack
  overflow).
- Cross-check with `fitsio`: every column of every table fixture, values
  and nulls.
- Fixtures to add: a table with `P` variable-length column, `TDIM`,
  `TNULL`, an ASCII `TABLE` (small; astropy can write them).

## Acceptance criteria

- No `new Function` or `eval` in the shipped bundle.
- Old and new binning outputs identical on all fixtures and filters.
- `fits-table.ts` under ~200 lines.
