# Spec 11 — Editing headers in place

## Context

astro-frames.io ("In-browser FITS & XISF native editor") shows the header
cards of a frame and should let the user change them and save the file:
fix an `OBJECT`, add `FILTER`, correct `DATE-OBS`, remove junk keywords.

fixi can already parse a header into an ordered model (spec 4: comments,
`CONTINUE`, `HIERARCH`, duplicates, commentary cards) and serialise one
(`Header::to_blocks`), and it writes new FITS files (spec 8). What it
cannot do is give back *the same file* with one HDU's header changed.

The files are large (tens to hundreds of MB, up to 100 at once in
astro-frames), so the edit must not copy, decode or re-encode the data:
only the header blocks change, every other byte stays as it was.

## Goal

1. **FITS, uncompressed images and tables** (phase 1): edit the cards of
   any HDU and get back the file as a list of parts, new header bytes plus
   byte ranges of the original, so that a browser builds the result as a
   `Blob` of `File` slices without ever loading the data.
2. **Tile-compressed FITS** (`.fz`, phase 2): edit the image header that
   lives in the compressed table's header, alongside the `Z*` keywords.
3. **XISF** (phase 3): edit the `FITSKeyword` elements (and, later, the
   properties) of an image, moving the data blocks as the XML grows.

Out of scope: gzip / bzip2-compressed files (`.fits.gz`), which would have
to be decompressed and compressed again; editing data; adding or removing
HDUs; writing XISF from scratch.

## Model: the cards a user may edit

An HDU's header splits into:

- **Locked cards**: what the data's layout and meaning depend on. They are
  kept as they are, in their places, and an edit that touches one is
  refused (`Error::InvalidArgument` naming the keyword and the HDU):
  `SIMPLE`, `XTENSION`, `BITPIX`, `NAXIS`, `NAXISn`, `EXTEND`, `PCOUNT`,
  `GCOUNT`, `GROUPS`, `BZERO`, `BSCALE`, `BLANK`, `TFIELDS`, and for tables
  `TFORMn`, `TBCOLn`, `TSCALn`, `TZEROn`, `TNULLn`, `THEAP`, `TDIMn`; for
  compressed images every `Z*` keyword and `ZTENSION`; `END`.
- **Managed cards**: `CHECKSUM` and `DATASUM`. fixi rewrites them (below);
  the user does not edit them.
- **Editable cards**: everything else, in order, including commentary
  cards (`HISTORY`, `COMMENT`, blank keyword), `HIERARCH` keywords and
  duplicates.

`Document::editable_cards(index) -> Vec<EditableCard>` lists the editable
cards of an HDU, each with its position, keyword, typed value, comment and
its original raw lines (one, or several with `CONTINUE`).

## The edit: the full list, not operations

The caller sends the complete, ordered list of editable cards it wants
(what an editable table holds after the user's changes). fixi rebuilds the
header as:

1. the locked cards, in their original order and form;
2. the editable cards, in the order given;
3. `CHECKSUM` / `DATASUM`, when the original had them (or when asked);
4. `END`, then blank padding to a multiple of 2880 bytes.

```rust
pub struct CardEdit {
    pub keyword: String,            // "OBJECT", "HIERARCH ESO DET DIT", "HISTORY", ""
    pub value: Option<Value>,       // None for commentary cards
    pub comment: Option<String>,    // the text after '/', or of a commentary card
    pub original: Option<usize>,    // position in editable_cards() it comes from, if any
}

pub struct HeaderEditOptions {
    pub checksum: ChecksumPolicy,   // Keep (default) | Always | Remove
}

pub enum ChecksumPolicy { Keep, Always, Remove }

pub enum Part {
    Bytes(Vec<u8>),                 // new bytes (the rebuilt header)
    Source { start: u64, end: u64 } // a byte range of the original, unchanged
}

pub struct HeaderEditResult {
    pub parts: Vec<Part>,           // in order; concatenated, the new file
    pub length: u64,
    pub header: Header,             // the new header, parsed back
    pub warnings: Vec<Warning>,
}

impl Document {
    pub fn editable_cards(&self, index: usize) -> Result<Vec<EditableCard>, Error>;
    pub fn edit_header(&self, index: usize, cards: &[CardEdit], options: &HeaderEditOptions)
        -> Result<HeaderEditResult, Error>;
}
```

Rules:

- **Untouched cards stay byte-identical.** A `CardEdit` whose `original`
  is set and whose keyword, value and comment equal the original card's
  is written with the original raw lines, so that alignment, precision
  (`1.50000E+01` stays as written) and quirks are kept. Only changed or
  new cards are formatted, by `Card::new` (spec 4's rules: fixed format
  for numbers, quoted strings with `''` escaping, `CONTINUE` for strings
  longer than a card, `HIERARCH` for keywords longer than 8 characters or
  with spaces).
- **Validation**, each error naming the HDU and the keyword: a locked or
  managed keyword in the list; a keyword with characters outside
  `A-Z 0-9 - _` (and spaces only after `HIERARCH`); a value that does not
  fit (a string too long for `HIERARCH`, a non-finite float); a comment on
  a commentary card longer than 72 characters (it is split into several
  cards instead, with a warning).
- **The data never moves in memory.** The result is: the bytes before the
  HDU's header (`Source`), the new header (`Bytes`), the HDU's data and
  every following HDU (`Source`). When the new header has as many 2880-byte
  blocks as the old one, the file keeps its length and the data its
  offset; otherwise everything after shifts by whole blocks, which FITS
  allows.
- **Checksums.** The data does not change, so `DATASUM` stays valid when
  it was. `Keep`: if the original had `CHECKSUM`, it is recomputed for the
  new header from `DATASUM` (which needs no data read); if it had
  `CHECKSUM` without `DATASUM`, the data sum is computed once (on a lazy
  document, by reading the data unit in chunks) and both are written.
  `Always` adds them when absent; `Remove` drops both. A `CHECKSUM` that did
  not verify before the edit is reported as a warning
  (`checksum_was_invalid`), not silently made valid.
- `Hdu` gains `header_offset: usize` (where its header starts), so the
  ranges are exact without re-scanning.
- Works on in-memory and lazy documents (spec 7): `edit_header` reads no
  data except for the `CHECKSUM`-without-`DATASUM` case.

Phase 2, tile-compressed images (done in 0.22.0: the image's own keywords
are edited in place in the table header; `ZHECKSUM` is removed after an
edit, since recomputing it would mean decompressing): the image header shown to the user is the
one reconstructed from the compressed table's header (spec 1). Editing it
means editing the table's header: editable cards are mapped back (an
image keyword is stored under its own name, the structural ones as
`Z*` equivalents, which stay locked), then the same rules apply to the
table HDU. The heap and data are untouched.

Phase 3, XISF (done in 0.23.0, as described below; the blocks move only when
the new XML no longer fits before the first one): the header is an XML document, followed by attached data
blocks at absolute offsets (`location="attachment:offset:size"`). An edit
rewrites the `FITSKeyword` elements of the image, rebuilds the XML, and
moves every attachment by the change in header length rounded up to the
file's block alignment (`XISF:BlockAlignmentSize`, often 4096), rewriting
the `location` attributes. Data blocks are copied as `Source` parts;
checksums on data blocks stay valid. Properties stay read-only in this
phase.

## WASM and TypeScript

- `fixi_doc_editable_cards(doc, index)` → JSON list;
  `fixi_doc_edit_header(doc, index, json)` → JSON `{ parts, length,
  header, cards, warnings }`, where a `Source` part is `{ start, end }` and
  a `Bytes` part refers to a returned buffer.
- `Fixi.open(source).editableCards(hdu)` and
  `Fixi.open(source).editHeader(hdu, cards, options) → { parts, length,
  header, warnings }` with `parts` as `Array<Uint8Array | { start: number,
  end: number }>`.
- `Fixi.editedBlob(file, result) → Blob`: `new Blob(parts.map(p =>
  p instanceof Uint8Array ? p : file.slice(p.start, p.end)))`. No copy of
  the data in JavaScript either.

## Saving, in astro-frames (separate change)

- The sidebar's header gets an edit mode: values and comments editable in
  place, cards added (with a keyword field), removed, reordered; locked
  cards shown with a lock and not editable; a "modified" marker on the
  frame (strip and title) until saved; undo of the pending edits.
- Save writes the file through the browser:
  - **Chrome, Edge, Brave** (File System Access): into the original file,
    after the browser's write permission prompt, when the frame came with
    a file handle: from the Open dialog (`showOpenFilePicker`, replacing
    the plain file input there), from a drop
    (`DataTransferItem.getAsFileSystemHandle()`), or from the OS once
    installed (`launchQueue` handles). The `Blob` of parts is written with
    `createWritable()`.
  - **Safari, Firefox**, and frames opened from a URL: a download of the
    edited copy, same name.
- Save to the cloud uploads the edited bytes. A file of that name already
  in the dataset is refused by the API today (duplicate name); the choice
  between replacing it, keeping both (renamed) or skipping is an open
  question for the Arcsecond side.

## Tests

- Rust unit tests (synthetic headers):
  - untouched cards byte-identical;
  - changed, added and removed cards;
  - reordering;
  - long strings with `CONTINUE`;
  - `HIERARCH`;
  - commentary cards, including splitting;
  - duplicates;
  - locked and managed keywords refused;
  - invalid keywords and values refused;
  - header growing and shrinking across a block boundary;
  - parts reassembled equal to the expected file;
  - data ranges equal to the original's;
  - checksums: kept, recomputed from `DATASUM`, computed when missing, removed, and a pre-existing bad checksum warned about;
  - multi-HDU files, editing the primary, a middle and the last HDU;
  - lazy documents.
- Every edited fixture re-opens with fixi and verifies (`verify_checksums`). The cross-check crate re-reads them with cfitsio and compares headers and data.
- Node test `test/edit-header.test.js`: editableCards / editHeader / editedBlob on the fixtures, including a 50 MB synthetic file whose edit must not allocate its size (heap measured before and after).
- Phase 2 and 3 add their own fixtures: an `.fz` written by `fpack`, and an XISF file with attachments and block alignment.

## Versioning

Phase 1: fixi-js 0.21.0 (minor bump, CHANGELOG). Phases 2 and 3: one minor
bump each. js9 needs nothing for phase 1: astro-frames calls fixi directly
for editing and hands JS9 the saved file as before.
