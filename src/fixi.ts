/* eslint-disable no-var */
/* eslint-disable prefer-template */

(function (root: any) {
  'use strict';

  var Fixi: any = {};

  FixiCore.initialize(Fixi);
  FixiCompliance.install(Fixi);
  FixiCompression.install(Fixi);
  FixiRuntime.install(Fixi);

  // Celestial WCS for callers outside JS9 (numbers, not JS9's strings):
  // Fixi.wcs.celestial(header) and the projection codes it knows.
  Fixi.wcs = { celestial: FixiWcsLite.celestial, projections: FixiWcsProjections.CODES.slice() };

  root.Fixi = Fixi;

  if (typeof module !== 'undefined' && module && module.exports) {
    module.exports = Fixi;
  }
}(typeof window !== 'undefined' ? window : globalThis));
