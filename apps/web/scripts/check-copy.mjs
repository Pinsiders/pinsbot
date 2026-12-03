// Fails the build if shipped source contains a long dash (em dash U+2014 or en dash U+2013),
// which the Pinsider design system forbids everywhere, or, in Pinmaker's own pages and
// components, a word the public site never uses (design system, section 15).
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

const roots = ['app', 'components', 'lib'];
const bad = /[\u2013\u2014]/;
const banned = /\b(on-chain|off-chain|onchain|offchain)\b/i;
// Vendored code is checked for dashes only; its comments are not Pinmaker's copy.
const vendored = (p) => p.includes('stageshow/kit') || p.includes('lib/client/wallet/wallets.ts');
const hits = [];
const words = [];
function walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p);
    else if (/\.(tsx?|css|json|md)$/.test(name)) {
      readFileSync(p, 'utf8').split('\n').forEach((line, i) => {
        if (bad.test(line)) hits.push(`${p}:${i + 1}`);
        if (!vendored(p) && banned.test(line)) words.push(`${p}:${i + 1}`);
      });
    }
  }
}
for (const r of roots) walk(r);
if (hits.length) {
  console.error(`Long dashes are not allowed (Pinsider design system):\n  ${hits.join('\n  ')}`);
}
if (words.length) {
  console.error(`Words the public site never uses (Pinsider design system, section 15):\n  ${words.join('\n  ')}`);
}
if (hits.length || words.length) process.exit(1);
console.log('copy check: no long dashes, no banned words');
