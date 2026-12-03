import { encodeQR } from 'qr';

/**
 * Stands in for cuer's QrCode module (cuer 0.0.3, which draws RainbowKit's QR codes);
 * next.config.ts points cuer's own file here.
 *
 * cuer asks qr for the bare module grid with `border: 0`. It depends on qr "~0", which
 * now installs qr 0.7, and qr 0.7 refuses a border under 1 (a QR code needs its quiet
 * zone), so every QR code in the connect dialog threw and took the page down. qr's own
 * advice for renderers like cuer is to ask for `border: 1` and slice that ring off, which
 * gives exactly the grid cuer expects. Everything else is cuer's code as published.
 *
 * @param {string} value
 * @param {{ errorCorrection?: 'low' | 'medium' | 'quartile' | 'high'; version?: number }} [options]
 */
export function create(value, options = {}) {
  const { errorCorrection, version } = options;
  const framed = encodeQR(value, 'raw', {
    border: 1,
    ecc: errorCorrection,
    scale: 1,
    version,
  });
  const grid = framed.slice(1, -1).map((row) => row.slice(1, -1));
  return {
    edgeLength: grid.length,
    finderLength: 7,
    grid,
    value,
  };
}
