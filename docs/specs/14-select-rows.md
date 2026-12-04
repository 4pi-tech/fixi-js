# Spec 14 — Rows of a table filtered and sorted

## Context

Astro-Frames shows table HDUs as a table, reading rows as the view
scrolls. Filtering or sorting them in JavaScript would mean reading every
column whole first, and a second filter language next to the one fixi
already has for binning event lists (spec 5).

## Goal

The rows of a table that pass a filter, in the order of a column, from
fixi in one call: a list of row numbers the caller reads through.

## Behaviour

- `Fixi.selectRows(source, hdu, { filter, sort, descending })` and
  `doc.selectRows(hdu, …)` on a lazy document: a `Uint32Array` of row
  numbers (from 0), in display order.
- `filter`: the binning filter's language (`table/filter.rs`):
  comparisons, `&&` `||` `!`, arithmetic, `col=lo:hi`, functions. Blank:
  every row. Unknown columns and syntax errors are errors.
- `sort`: a column by name (case-insensitive) or field number from 1;
  numbers (logicals as 0 / 1, 64-bit integers as doubles) or strings.
  Stable; NaN, null and blank strings last in both directions. Columns
  of several values per row, variable-length and complex columns cannot
  be sorted on (an error that says so).
- Rust: `fixi::table::select_rows(&Table, &SelectOptions)`; WASM:
  `fixi_doc_select_rows` (a blob of little-endian u32, `{count, total}`).

## Tests

- `rust/fixi/src/table_tests.rs` (`rows_selected_and_sorted`): the events
  fixture, against counts and orders computed from its columns.
- `test/select-rows.test.js`: both entry points, errors.
