// Streams reference quotes to the engine over a localhost-only WebSocket.
// Messages: {"market":"US500USDT","symbol":"SP:SPX","last":7255.1,"ts":1795470000000}
import { watchQuotes } from '@mathieuc/tradingview/data';
import { WebSocketServer } from 'ws';

import { SYMBOLS } from './symbols.mjs';

const PORT = Number(process.env.TV_FEED_PORT ?? 8790);
const wss = new WebSocketServer({ host: '127.0.0.1', port: PORT });
const last = new Map();
const marketOf = Object.fromEntries(Object.entries(SYMBOLS).map(([m, s]) => [s, m]));

function broadcast(msg) {
  const text = JSON.stringify(msg);
  for (const c of wss.clients) if (c.readyState === 1) c.send(text);
}

wss.on('connection', (ws) => {
  for (const msg of last.values()) ws.send(JSON.stringify(msg)); // current state on connect
});

async function start() {
  try {
    const watcher = await watchQuotes(
      { symbols: Object.values(SYMBOLS), fields: ['lp'] },
      {
        onData: (symbol, quote) => {
          if (quote.lp === undefined) return;
          const msg = { market: marketOf[symbol], symbol, last: quote.lp, ts: Date.now() };
          last.set(symbol, msg);
          broadcast(msg);
        },
        onError: (error) => {
          console.error('tradingview error:', error.message);
          watcher.stop();
          setTimeout(start, 5_000); // the engine pauses US500/US100 while this is down
        },
      },
    );
  } catch (error) {
    console.error('tradingview connect failed:', error.message);
    setTimeout(start, 5_000);
  }
}

await start();
console.log(`tv-feed on ws://127.0.0.1:${PORT} for ${Object.values(SYMBOLS).join(', ')}`);
