namespace FixiRustAdapter {
  function adapterStrictMode(adapter: any): boolean {
    const mode = FixiRustAdapterShared.normalizeComplianceMode(
      adapter && adapter.options ? adapter.options.fitsCompliance : "strict"
    );
    return mode === "strict";
  }

  function invokeHandler(handler: any, hdu: any, options: any): void {
    if (typeof handler === "function") {
      handler(hdu, options);
      return;
    }
    throw new Error("FITS handler callback is required");
  }

  export function createAdapter(): any {
    const wcsLite = typeof FixiWcsLite !== "undefined" ? FixiWcsLite : null;
    const supportsWcsLite = !!(
      wcsLite &&
      typeof wcsLite.initwcs === "function" &&
      typeof wcsLite.pix2wcs === "function" &&
      typeof wcsLite.wcs2pix === "function"
    );

    const adapter: any = {
      name: "fixi",
      backend: "rust-wasm",
      source: "fixi-core",
      wcsInitMode: "header",
      options: {},
      capabilities: {
        fits: true,
        wcs: supportsWcsLite,
        scaling: true,
        reprojection: false,
        analysis: false,
        compression: true,
        photometry: true
      }
    };

    adapter.vfile = function vfile(name: any, data: any): string {
      return FixiRustAdapterVfs.vfile(name, data);
    };
    adapter.vread = function vread(name: any, mode?: any): any {
      return FixiRustAdapterVfs.vread(name, mode);
    };
    adapter.vunlink = function vunlink(name: any): number {
      return FixiRustAdapterVfs.vunlink(name);
    };
    adapter.vsize = function vsize(name: any): number {
      return FixiRustAdapterVfs.vsize(name);
    };
    adapter.vmount = function vmount(mount: any, target: any): number {
      return FixiRustAdapterVfs.vmount(mount, target);
    };
    adapter.listhdu = function listhdu(name: any): string | null {
      return FixiRustAdapterVfs.listhdu(name);
    };
    adapter.imsection = function imsection(iname: any, oname: any, section: any, filter: any): number {
      return FixiRustAdapterMontage.imsection(iname, oname, section, filter);
    };

    adapter.handleFITSFile = function handleFITSFile(file: any, options: any, handler: any): void {
      const strict = adapterStrictMode(adapter);
      const callback = typeof handler === "function" ? handler : adapter.options.handler;

      void FixiRustAdapterHdu.resolveAndExtract(file, options, strict, adapter)
        .then(({ hdu }) => {
          invokeHandler(callback, hdu, options);
        })
        .catch((error) => {
          FixiRustAdapterShared.reportAsyncError(adapter, error);
        });
    };

    adapter.getFITSImage = function getFITSImage(fits: any, hdu: any, options: any, handler: any): void {
      const strict = adapterStrictMode(adapter);
      const callback = typeof handler === "function" ? handler : adapter.options.handler;

      let source = fits && fits.__fixiSource ? fits.__fixiSource : null;
      if (!source && fits && fits.file) {
        source = fits.file;
      }
      if (!source && hdu && hdu.fits && hdu.fits.__fixiSource) {
        source = hdu.fits.__fixiSource;
      }
      if (!source && hdu && hdu.file) {
        source = hdu.file;
      }

      if (!source) {
        // Synchronous: thrown to the caller (after options.error).
        FixiRustAdapterShared.reportError(adapter, "unable to resolve FITS source for getFITSImage()");
        return;
      }

      const mergedOptions = Object.assign({}, options || {});
      if (mergedOptions.extname === undefined && hdu && hdu.fits && hdu.fits.extname) {
        mergedOptions.extname = hdu.fits.extname;
      }
      if (mergedOptions.extnum === undefined && hdu && hdu.fits && hdu.fits.extnum !== undefined) {
        mergedOptions.extnum = hdu.fits.extnum;
      }

      void FixiRustAdapterHdu.resolveAndExtract(source, mergedOptions, strict, adapter)
        .then(({ hdu: nextHdu }) => {
          invokeHandler(callback, nextHdu, mergedOptions);
        })
        .catch((error) => {
          FixiRustAdapterShared.reportAsyncError(adapter, error);
        });
    };

    adapter.cleanupFITSFile = function cleanupFITSFile(fits: any): void {
      if (!fits) {
        return;
      }

      if (fits.__fixiSource) {
        FixiRustAdapterSource.clearSourceCache(fits.__fixiSource);
      }
    };

    adapter.maxFITSMemory = function maxFITSMemory(): void {
      // no-op for Rust/WASM parser backend (streamless in-memory decode)
    };

    adapter.computeZscale = function computeZscale(
      data: ArrayLike<number>,
      width: number,
      height: number,
      bitpix: number,
      options: any
    ): { z1: number; z2: number; samples: number; algorithm: string } {
      if (!data || typeof (data as any).length !== "number") {
        throw new Error("computeZscale() requires an array-like image payload");
      }

      try {
        return FixiWasmRuntime.computeZscale(data, Number(width || 0), Number(height || 0), options || {});
      } catch (_error) {
        return FixiRustAdapterZscale.computeZscaleRange(data, Number(width || 0), Number(height || 0), options || {});
      }
    };

    adapter.computeStarMetrics = function computeStarMetrics(
      data: ArrayLike<number>,
      width: number,
      height: number,
      options: any
    ): any {
      if (!data || typeof (data as any).length !== "number") {
        throw new Error("computeStarMetrics() requires an array-like image payload");
      }
      return FixiWasmRuntime.computeStarMetrics(
        data,
        Number(width || 0),
        Number(height || 0),
        options || {}
      );
    };

    if (supportsWcsLite && wcsLite) {
      adapter.initwcs = function initwcs(headerText: any, hlen: any): number {
        return wcsLite.initwcs(headerText, hlen);
      };
      adapter.freewcs = function freewcs(wcs: any): number {
        return wcsLite.freewcs(wcs);
      };
      adapter.wcsinfo = function wcsinfo(wcs: any): string | null {
        return wcsLite.wcsinfo(wcs);
      };
      adapter.wcssys = function wcssys(wcs: any, system: any): string | null {
        return wcsLite.wcssys(wcs, system);
      };
      adapter.wcsunits = function wcsunits(wcs: any, units: any): string | null {
        return wcsLite.wcsunits(wcs, units);
      };
      adapter.pix2wcs = function pix2wcs(wcs: any, xpix: any, ypix: any): string | null {
        return wcsLite.pix2wcs(wcs, xpix, ypix);
      };
      adapter.wcs2pix = function wcs2pix(wcs: any, lon: any, lat: any): string | null {
        return wcsLite.wcs2pix(wcs, lon, lat);
      };
      adapter.reg2wcs = function reg2wcs(wcs: any, regstr: any): string {
        return wcsLite.reg2wcs(wcs, regstr);
      };
      adapter.saostrtod = function saostrtod(value: any): number {
        return wcsLite.saostrtod(value);
      };
      adapter.saodtostr = function saodtostr(value: any, vtype: any, prec: any): string {
        return wcsLite.saodtostr(value, vtype, prec);
      };
      adapter.saodtype = function saodtype(): number {
        return wcsLite.saodtype();
      };
    }

    return adapter;
  }

  export async function inspectSource(source: any, strict: boolean): Promise<FixiFitsSummary> {
    const cache = await FixiRustAdapterSource.getCacheEntry(source, strict);
    return cache.summary;
  }

  export async function extractFromSource(source: any, hduIndex: number, strict: boolean): Promise<any> {
    return FixiRustAdapterHdu.extractFromSource(source, hduIndex, strict);
  }
}
