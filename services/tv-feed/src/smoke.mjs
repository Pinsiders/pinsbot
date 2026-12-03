// One-shot check: read a quote for each reference symbol, print it, exit.
import { getQuotes } from '@mathieuc/tradingview/data';

import { SYMBOLS } from './symbols.mjs';

const symbols = Object.values(SYMBOLS);
const quotes = await getQuotes({ symbols, fields: 'price' });
let missing = 0;
for (const [market, symbol] of Object.entries(SYMBOLS)) {
  const q = quotes[symbol];
  if (!q || q.lp === undefined) {
    missing += 1;
    console.error(`no quote for ${symbol}`);
    continue;
  }
  console.log(JSON.stringify({ market, symbol, last: q.lp, ts: Date.now() }));
}
process.exit(missing ? 1 : 0);
