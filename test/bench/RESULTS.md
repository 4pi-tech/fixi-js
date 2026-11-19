# Decode benchmark results

Synthetic 4096 x 4096 images (16.8 M pixels), decoded through the document
API. Apple M-series laptop, Node 24, release builds. WASM figures are the
median of 9 runs of `npm run bench` (decode only: the image stays in WASM
memory); native figures are criterion medians (`cargo bench -p fixi`).

## Spec 9 (fixi 0.12.0)

| Case | WASM before (0.11) | WASM after | WASM after, SIMD build | Native before | Native after |
|---|---:|---:|---:|---:|---:|
| BITPIX 16, BZERO 32768 | 28.2 ms | 10.5 ms (2.7x) | 3.0 ms (9.4x) | 18.0 ms | 2.0 ms (9.0x) |
| BITPIX 16, BSCALE 0.5 | 28.3 ms | 21.8 ms (1.3x) | 21.9 ms | 18.0 ms | 9.5 ms (1.9x) |
| BITPIX 32 | 34.0 ms | 13.0 ms (2.6x) | 10.0 ms (3.4x) | 18.0 ms | 7.1 ms (2.5x) |
| BITPIX -32 | 26.8 ms | 14.2 ms (1.9x) | 14.4 ms | 18.0 ms | 7.6 ms (2.4x) |
| BITPIX -64 | 33.2 ms | 28.4 ms (1.2x) | 28.4 ms | 18.0 ms | 9.8 ms (1.8x) |

"SIMD build" is the default `npm run build:wasm` since 0.12.0
(`-C target-feature=+simd128`); "WASM after" is `npm run build:wasm:scalar`.
Same source: with SIMD the compiler vectorises the integer loops. Copying the pixels
out to a JS `Float32Array` adds 2-5 ms in every case.

What made the difference, and what did not:

- Integer data whose `BZERO` is an integer and `BSCALE = 1` (identity
  included) is decoded in integers, which is exact, so the old f64 rounding
  cannot differ. For BITPIX 16 the loop runs in 32-bit integers.
- `as_chunks::<N>()` instead of indexing each byte of a `chunks_exact`
  slice: removes up to 8 bounds checks per pixel.
- Min / max: `f64::min` is a software `fmin` call per pixel in WASM (its
  native `min` propagates NaN); branch-free selects chain each pixel to the
  previous one (3x slower natively); accumulators captured by `&mut` in a
  closure or passed by `&mut` to a function live in WASM linear memory. The
  fast form is a compare that is almost never true, calling a cold function
  by value.
- Two passes (convert, then min / max over the raw values) or blocked
  loops: faster with SIMD, slower without; not kept.
