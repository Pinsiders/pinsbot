// Fails the build if shipped source contains a long dash (em dash U+2014 or en dash U+2013).
// The Pinsider design system forbids them everywhere.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

const roots = ['app', 'components', 'lib'];
const bad = /[\u2013\u2014]/;
const hits = [];
function walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p);
    else if (/\.(tsx?|css|json|md)$/.test(name)) {
      readFileSync(p, 'utf8').split('\n').forEach((line, i) => {
        if (bad.test(line)) hits.push(`${p}:${i + 1}`);
      });
    }
  }
}
for (const r of roots) walk(r);
if (hits.length) {
  console.error(`Long dashes are not allowed (Pinsider design system):\n  ${hits.join('\n  ')}`);
  process.exit(1);
}
console.log('copy check: no long dashes');
