/* eslint-disable no-var */
/* eslint-disable prefer-template */

(function (root: any) {
  'use strict';

  var Fixi: any = {};

  FixiCore.initialize(Fixi);
  FixiCompliance.install(Fixi);
  FixiCompression.install(Fixi);
  FixiRuntime.install(Fixi);

  root.Fixi = Fixi;

  if (typeof module !== 'undefined' && module && module.exports) {
    module.exports = Fixi;
  }
}(typeof window !== 'undefined' ? window : globalThis));
