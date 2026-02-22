namespace FixiCompression {
  export function install(Fixi: any): void {
    Fixi.registerCompressionDecoder = function registerCompressionDecoder(name: any, decoder: any): any {
      const key = FixiCore.normalizeCompressionName(name);
      if (!key) {
        throw new Error('Fixi.registerCompressionDecoder() requires a decoder name');
      }
      if (typeof decoder !== 'function') {
        throw new Error('Fixi.registerCompressionDecoder(\'' + key + '\') requires a function');
      }
      Fixi.compressionDecoders[key] = decoder;
      return decoder;
    };

    Fixi.unregisterCompressionDecoder = function unregisterCompressionDecoder(name: any): boolean {
      const key = FixiCore.normalizeCompressionName(name);
      if (!key || !Fixi.compressionDecoders[key]) {
        return false;
      }
      delete Fixi.compressionDecoders[key];
      return true;
    };

    Fixi.getCompressionDecoder = function getCompressionDecoder(name: any): any {
      const key = FixiCore.normalizeCompressionName(name);
      if (!key) {
        return null;
      }
      return Fixi.compressionDecoders[key] || null;
    };
  }
}
