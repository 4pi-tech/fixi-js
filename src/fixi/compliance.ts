namespace FixiCompliance {
  function buildJS9Options(globalOpts: any, userFits: any): any {
    let options: any = {
      extlist: "",
      table: { bin: 1 },
      image: { bin: 1 }
    };

    if (userFits) {
      options.extlist = userFits.extlist;
      options.table = {
        xdim: userFits.xdim,
        ydim: userFits.ydim,
        bin: userFits.bin || 1
      };
      options.image = {
        xdim: userFits.ixdim || userFits.xmax,
        ydim: userFits.iydim || userFits.ymax,
        bin: userFits.ibin || 1
      };
      return options;
    }

    if (!globalOpts) {
      return options;
    }

    options.extlist = globalOpts.extlist;
    options.table = { bin: (globalOpts.table && globalOpts.table.bin) || 1 };

    if (globalOpts.table && globalOpts.table.xdim !== undefined && globalOpts.table.xdim !== null) {
      options.table.xdim = globalOpts.table.xdim;
    } else if (globalOpts.dims !== undefined && globalOpts.dims !== null) {
      options.table.xdim = globalOpts.dims[0];
    }

    if (globalOpts.table && globalOpts.table.ydim !== undefined && globalOpts.table.ydim !== null) {
      options.table.ydim = globalOpts.table.ydim;
    } else if (globalOpts.dims !== undefined && globalOpts.dims !== null) {
      options.table.ydim = globalOpts.dims[1];
    }

    options.image = { bin: (globalOpts.image && globalOpts.image.bin) || 1 };

    if (globalOpts.image && globalOpts.image.xdim !== undefined && globalOpts.image.xdim !== null) {
      options.image.xdim = globalOpts.image.xdim;
    } else if (globalOpts.xmax !== undefined && globalOpts.xmax !== null) {
      options.image.xdim = globalOpts.xmax;
    }

    if (globalOpts.image && globalOpts.image.ydim !== undefined && globalOpts.image.ydim !== null) {
      options.image.ydim = globalOpts.image.ydim;
    } else if (globalOpts.ymax !== undefined && globalOpts.ymax !== null) {
      options.image.ydim = globalOpts.ymax;
    }

    return options;
  }

  function normalizeRequestOptions(opts: any): FixiRequestOptions {
    const normalized: any = FixiCore.cloneShallow(opts);

    if (typeof normalized.extension === "string") {
      normalized.extension = normalized.extension.trim();
      if (/^[+-]?\d+$/.test(normalized.extension)) {
        normalized.extension = parseInt(normalized.extension, 10);
      }
    }

    if (typeof normalized.extnum === "string" && /^[+-]?\d+$/.test(normalized.extnum.trim())) {
      normalized.extnum = parseInt(normalized.extnum, 10);
    }

    if (typeof normalized.extname === "string") {
      normalized.extname = normalized.extname.trim();
    }

    if (typeof normalized.filter === "string") {
      normalized.filter = normalized.filter.trim();
    }

    if (typeof normalized.columns === "string") {
      normalized.columns = normalized.columns.trim();
    }

    if (typeof normalized.extlist === "string") {
      normalized.extlist = normalized.extlist.trim();
    }

    if (typeof normalized.binMode === "string") {
      normalized.binMode = normalized.binMode.trim();
    }

    if (typeof normalized.bin === "string") {
      normalized.bin = normalized.bin.trim();
    }

    return normalized;
  }

  function validateHDU(Fixi: any, hdu: any, mode: FixiComplianceMode, adapter: any): boolean {
    const strictMode = FixiCore.normalizeComplianceMode(Fixi, mode);
    if (strictMode !== Fixi.COMPLIANCE_MODES.STRICT) {
      return true;
    }

    if (!hdu || typeof hdu !== "object") {
      FixiCore.raiseComplianceError(adapter, "FITS strict mode: missing HDU object");
    }

    const header = FixiCore.getHeader(hdu);

    let bitpix = FixiCore.toNumber(hdu.bitpix);
    if (bitpix === null && header) {
      bitpix = FixiCore.toNumber((header as any).BITPIX);
    }

    if (bitpix === null || !FixiCore.validateBitpix(bitpix)) {
      FixiCore.raiseComplianceError(adapter, "FITS strict mode: invalid or missing BITPIX");
    }

    let naxis = FixiCore.toNumber(hdu.naxis);
    if (naxis === null && header) {
      naxis = FixiCore.toNumber((header as any).NAXIS);
    }

    if (naxis === null || naxis < 0) {
      FixiCore.raiseComplianceError(adapter, "FITS strict mode: invalid or missing NAXIS");
    }

    if (naxis > 0) {
      if (!Array.isArray(hdu.axis)) {
        FixiCore.raiseComplianceError(adapter, "FITS strict mode: missing axis dimensions");
      }

      for (let i = 1; i <= naxis; i += 1) {
        const axisDim = FixiCore.getAxisDimension(hdu.axis, i);
        if (axisDim === null || axisDim < 0) {
          FixiCore.raiseComplianceError(adapter, "FITS strict mode: invalid NAXIS" + i + " dimension");
        }
      }
    }

    return true;
  }

  export function install(Fixi: any): void {
    Fixi.buildJS9Options = buildJS9Options;
    Fixi.normalizeRequestOptions = normalizeRequestOptions;
    Fixi.validateHDU = function validate(hdu: any, mode: FixiComplianceMode, adapter: any): boolean {
      return validateHDU(Fixi, hdu, mode, adapter || null);
    };
  }
}
