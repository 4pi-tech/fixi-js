#!/bin/sh
# Regenerates test/data/compressed/tiles/*.fz with fpack (cfitsio).
#   macOS: brew install cfitsio      Debian/Ubuntu: apt install libcfitsio-bin
# Usage: sh test/data/scripts/make-fpack-fixtures.sh
# Sources (uncompressed) are rebuilt by make-fpack-sources.js and also kept
# in tiles/src/ so tests can compare lossless decompression against them.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out="$here/../compressed/tiles"
src="$out/src"
mkdir -p "$src"
node "$here/make-fpack-sources.js" "$src"

pack() { # pack <output> <input> <fpack flags...>
  name=$1; input=$2; shift 2
  rm -f "$out/$name"
  fpack "$@" -O "$out/$name" "$src/$input"
}

# Integer images (lossless).
pack int16.rice.fits.fz     int16.fits -r
pack int16.gzip1.fits.fz    int16.fits -g1
pack int16.gzip2.fits.fz    int16.fits -g2
pack int16.none.fits.fz     int16.fits -d
pack int16.tiles2d.rice.fits.fz int16.fits -r -t 64,48
pack int16-blank.rice.fits.fz int16-blank.fits -r

# Quantized floats, fixed dithering seed 42 so the output is reproducible.
pack float.q4.d1.fits.fz       float32.fits -r -q42 4
pack float.q4.d2.fits.fz       float32-nan.fits -r -qz42 4
pack float.q4.nodither.fits.fz float32.fits -r -q0 4
pack float.tiles2d.d1.fits.fz  float32.fits -r -q42 4 -t 64,48
pack withnulls.rice.fits.fz    float32-nan.fits -r -q42 4
pack float.gzip2.q4.fits.fz    float32.fits -g2 -q42 4

# Lossless floats: GZIP_COMPRESSED_DATA / gzip of the raw IEEE bytes.
pack float.lossless.fits.fz    float32.fits -g -q 0

# Phase B codecs (fixi reports them as unsupported until implemented).
pack int16.hcomp.fits.fz    int16.fits -h
pack mask.plio.fits.fz      mask-i16.fits -p

ls -l "$out"
