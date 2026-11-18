# Spec 4 — Ordered header model, `CONTINUE`, `HIERARCH`

## Context

`parse_hdus` stores keywords in a `BTreeMap<String, HeaderValue>`:

- Order is lost (the raw `cards: Vec<String>` is kept alongside, but
  unstructured).
- `HISTORY` / `COMMENT` are stored as `HISTORY__0`, `HISTORY__1`, … — a
  workaround, not a model.
- A value keyword repeated twice: the last silently wins.
- Comments (`/ …`) are discarded.
- `CONTINUE` long strings are not joined.
- `HIERARCH` keywords (ESO convention, very common in ESO and VLT data:
  `HIERARCH ESO DET CHIP NAME = 'CCD-44'`) are not parsed at all, since
  the keyword is taken from columns 1–8 and the `=` is not in column 9.
- Integers beyond `i64` and complex values are parsed as strings or
  floats.
- `fits-table.ts` contains a **second, independent header parser** in
  TypeScript (`parseFitsHdus`, `parseCardValue`), which can disagree
  with the Rust one.

Prerequisite: spec 6.

## Model

```rust
pub struct Header { cards: Vec<Card> }

pub struct Card {
    pub keyword: String,          // "NAXIS1", "ESO DET CHIP NAME" for HIERARCH, "HISTORY", "" for blank
    pub kind: CardKind,           // Value | Commentary | Hierarch | End
    pub value: Option<Value>,
    pub comment: Option<String>,
    pub raw: Vec<String>,         // the 80-char card(s), several if CONTINUE was used
}

pub enum Value {
    Logical(bool),
    Integer(i64),
    BigInteger(String),           // exact decimal text when it does not fit i64 (e.g. unsigned BZERO for 64-bit)
    Real(f64),
    Complex(f64, f64),            // "(1.0, 2.0)"
    String(String),               // quotes removed, '' unescaped, trailing spaces trimmed
    Undefined,                    // "KEY =" with nothing after
}

impl Header {
    pub fn get(&self, key: &str) -> Option<&Value>;          // first occurrence, case-insensitive
    pub fn get_all(&self, key: &str) -> impl Iterator<Item=&Card>;
    pub fn history(&self) -> impl Iterator<Item=&str>;
    pub fn comments(&self) -> impl Iterator<Item=&str>;
    pub fn iter(&self) -> impl Iterator<Item=&Card>;          // file order
    pub fn get_i64 / get_f64 / get_str / get_bool;          // typed helpers with conversions
}
```

Duplicate value keywords: `get` returns the **first** occurrence (cfitsio
behaviour) and a `Warning { code: "duplicate_keyword" }` is emitted at
parse time.

## Parsing rules (FITS Standard 4.0 §4)

- Value indicator `= ` in columns 9–10 → value card. Otherwise
  commentary card (`COMMENT`, `HISTORY`, blank keyword, or any keyword
  without `= `).
- Value field: string in single quotes with `''` escaping; comment starts
  at the first `/` **outside** quotes.
- Fixed and free format numbers; `D` exponent allowed for reals.
- `T` / `F` logical.
- **`CONTINUE` convention**: a string value ending with `&` is continued
  by following `CONTINUE` cards (`CONTINUE  'more text&'`). Join them
  (drop the `&`), keep all raw cards in `Card::raw`, and the comment of
  the last card. A `CONTINUE` card not preceded by a `&`-terminated
  string is a commentary card + warning.
- **`HIERARCH` convention**: card starting with `HIERARCH `; keyword is
  the text between `HIERARCH` and `=`, whitespace-normalised (single
  spaces), e.g. `ESO DET CHIP NAME`. Value parsed as usual after `=`.
- Strict mode: invalid keyword characters (outside `A-Z 0-9 - _`) in
  standard keywords → error; compat: warning.
- Non-ASCII bytes in a card: strict → error; compat → replace and warn.

## JSON / TypeScript

- Keep the current `header` object exactly as it is (flat map, same
  `HISTORY__n` keys) for backward compatibility with JS9.
  - Add `HIERARCH` keys to it under their normalised name
    (`"ESO DET CHIP NAME"`). Verify JS9 tolerates keys with spaces.
  - Joined `CONTINUE` strings replace the truncated value.
- Add `headerCards: [{ keyword, kind, value, valueType, comment }]` in
  file order. `BigInteger` serialised as a string, `Complex` as
  `[re, im]`.
- Expose `Fixi.getHeader(source, hdu)` returning `headerCards`.

## Remove the TypeScript header parser

Once spec 5 is done, `fits-table.ts` must use the Rust-side header.
Until then, at minimum add a Node test asserting the TS and Rust parsers
agree on every fixture (keyword set, values), so divergences surface.

## Tests

- Synthetic cards for every rule above, including: `''` inside strings,
  `/` inside strings, `CONTINUE` over 3 cards, `HIERARCH` with and
  without spaces around `=`, `BZERO = 9223372036854775808`, complex
  value, undefined value, duplicate keyword.
- A real ESO fixture with `HIERARCH` cards (small, e.g. a cropped
  La Silla / VLT raw frame header with a 1×1 image) in `test/data/fits/`.
- Cross-check with `fitsio` on all fixtures: same values for every
  standard keyword (`fitsio` `read_key` per keyword); same long string
  for `CONTINUE`.

## Acceptance criteria

- Round-trip: for every fixture, `Header` → raw cards reproduces the
  original header blocks byte for byte (prepares spec 8).
- No behaviour change for JS9 (snapshot test from spec 6), other than
  new keys and joined long strings.
