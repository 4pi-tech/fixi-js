# Spec 9 — Decode loop performance

## Context

`fits.rs::decode_image_hdu` decodes pixel by pixel:

```rust
for i in 0..pixel_count {
    let value = decode_scalar(bitpix, &raw[start..start + bytes_per_pixel])?;
    let scaled = bzero + bscale * value;
    // min/max update, push
}
```

Per pixel: a `match` on `BITPIX`, a slice bounds check, a `try_into`
returning `Result`, a `?`, an f64 multiply-add even when `BZERO = 0`,
`BSCALE = 1`, and a `Vec::push`. For an 80 MB image (20 M pixels of 32
bits) this is far slower than necessary. XISF decoding and zscale's
`parse_f32_le_values` have similar patterns.

Prerequisite: spec 6 (do it in the new crate). Coordinate with specs 2
and 3, which touch the same loop; if they are already merged, keep their
behaviour exactly.

## Goal

Same output, bit for bit, at least 3× faster on large images in Node
(release WASM build). No `unsafe`.

## Changes

1. **Dispatch once.** One monomorphised function per stored type,
   selected by a single `match` outside the loop:

   ```rust
   fn decode<T: BigEndianSample>(raw: &[u8], out: &mut [f32], scaling: Scaling, blank: Option<i64>) -> Stats
   ```

   Iterate with `raw.chunks_exact(size_of::<T>())` zipped with
   `out.iter_mut()` — no indexing, no `Result` in the loop.
2. **Identity fast path.** When `BZERO = 0` and `BSCALE = 1`, skip the
   multiply-add. For `BITPIX = -32` with identity scaling, the loop is a
   pure byte swap.
3. **Pre-allocate** the output (`vec![0.0; n]` or `Vec::with_capacity` +
   `extend`), no per-pixel `push`.
4. **Min/max/NaN count** in the same pass, but with `f32::min`/`max` on
   finite values only (spec 2 semantics); consider computing min/max in
   chunks to let LLVM vectorise.
5. **SIMD**: enable `-C target-feature=+simd128` for the WASM build
   **only if** all supported browsers in the JS9 / astro-processing
   target matrix support WebAssembly SIMD (all current evergreen
   browsers do; check Safari version requirement). Make it a build
   flag, not a code fork.
6. Apply the same treatment to XISF sample decoding and to the
   f32-from-bytes conversion used by analysis entry points (which spec 6
   should mostly remove anyway).

## Benchmarks

- Add `rust/fixi/benches/decode.rs` (criterion, native) and a Node
  script `test/bench/decode.bench.js` (WASM) that decodes synthetic
  4096×4096 images for `BITPIX` 16 (with `BZERO = 32768`), 32, -32,
  -64.
- Record before/after numbers in the PR description and in
  `test/bench/RESULTS.md`.

## Tests

- Existing tests + snapshot test (spec 6): outputs bit-identical.
- Property test: random buffers for every `BITPIX`, random
  `BZERO`/`BSCALE`/`BLANK`, new decoder == old decoder (keep the old one
  in the test module as the reference implementation).

## Acceptance criteria

- ≥ 3× speed-up on the 4096×4096 `BITPIX = 16` case in Node.
- No `unsafe`, no output change.
