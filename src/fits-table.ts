// FITS tables for the JS9 adapter: a thin layer over the Rust table code
// (spec 5). Event binning, filters and column reads all run in WASM; the
// TypeScript header parser and the code-generating filter compiler are gone.
namespace FixiFitsTable {
  // HDU kinds JS9 bins as event tables (as fixi always has; ASCII TABLE
  // HDUs are read with Fixi.readTable / readColumn, not binned).
  const BINNABLE: Record<string, boolean> = {
    bintable: true,
    a3dtable: true,
    "3dtable": true
  };

  export function isTableHdu(hdu: FixiHduSummary | null | undefined): boolean {
    return !!hdu && !!BINNABLE[String(hdu.kind || "").toLowerCase()];
  }

  /**
   * Bins the events of table HDU `hduIndex` into a JS9 image. `request` is
   * JS9's (bin, xdim, ydim, xcen, ycen, filter, columns, binMode),
   * `defaults` the adapter options (`table: {bin, xdim, ydim}`, binMode).
   */
  export function extractTableImage(
    document: FixiWasmRuntime.WasmDocument,
    hduIndex: number,
    request: FixiRequestOptions,
    defaults: any
  ): FixiTableBinningResult {
    const table = (defaults && defaults.table) || {};
    const pick = (v: any) => (v === undefined ? null : v);
    const binned = document.binTable(hduIndex, {
      bin: pick(request.bin),
      xdim: pick(request.xdim),
      ydim: pick(request.ydim),
      xcen: pick(request.xcen),
      ycen: pick(request.ycen),
      filter: pick(request.filter),
      columns: pick(request.columns),
      binMode: pick(request.binMode),
      defaults: {
        bin: pick(table.bin),
        xdim: pick(table.xdim),
        ydim: pick(table.ydim),
        binMode: pick(defaults && defaults.binMode)
      }
    });
    const meta = binned.meta;
    return {
      image: binned.image,
      dmin: Number(meta.dmin),
      dmax: Number(meta.dmax),
      axis: [0, Number(meta.nx), Number(meta.ny)],
      bitpix: 32,
      naxis: 2,
      head: meta.head,
      cards: meta.cards,
      table: meta.table
    };
  }
}
