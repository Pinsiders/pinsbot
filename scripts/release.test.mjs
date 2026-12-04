// node --test scripts/
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';

import { bump, levelOf, next, plan, tag } from './release.mjs';

test('versions move by level, and the manifest is a floor', () => {
  assert.equal(bump('0.1.9', 'patch'), '0.1.10');
  assert.equal(bump('0.1.9', 'minor'), '0.2.0');
  assert.equal(bump('0.9.3', 'major'), '1.0.0');
  assert.equal(next(null, 'patch', '0.1.0'), '0.1.0', 'a first release is the manifest version');
  assert.equal(next('0.1.4', 'patch', '0.1.0'), '0.1.5');
  assert.equal(next('0.1.4', 'patch', '1.0.0'), '1.0.0', 'raising the manifest jumps');
  assert.throws(() => bump('1.2', 'patch'));
});

test('commit messages choose the level', () => {
  assert.equal(levelOf(['Fix the footer', 'Tidy']), 'patch');
  assert.equal(levelOf(['New codes table [minor]', 'Tidy']), 'minor');
  assert.equal(levelOf(['x [minor]', 'Drop the old API\n\nBREAKING CHANGE: /api/v0 is gone']), 'major');
  assert.equal(levelOf(['[MAJOR] launch']), 'major');
});

// A scratch repository laid out like PINS.
const repo = mkdtempSync(path.join(tmpdir(), 'pins-release-'));
after(() => rmSync(repo, { recursive: true, force: true }));
const git = (...args) => execFileSync('git', args, { cwd: repo, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
const write = (file, text) => {
  mkdirSync(path.dirname(path.join(repo, file)), { recursive: true });
  writeFileSync(path.join(repo, file), text);
};
const commit = (message) => {
  git('add', '-A');
  git('-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', message);
};
const tagAll = (p) => {
  for (const [k, v] of [['user.name', 't'], ['user.email', 't@t']]) git('config', k, v);
  return tag(p, { cwd: repo });
};

test('a release ships only the parts that changed', () => {
  git('init', '-q', '-b', 'main');
  write('package.json', '{"version":"0.1.0"}');
  write('apps/web/package.json', '{"version":"0.1.0"}');
  write('apps/web/page.tsx', 'a');
  write('Cargo.toml', '[workspace.package]\nversion = "0.1.0"\n');
  write('crates/bot/src/main.rs', 'a');
  write('deploy/k3s/pins.yaml', 'a');
  write('README.md', 'a');
  commit('First');

  const first = plan({ cwd: repo });
  assert.equal(first.release, true);
  assert.deepEqual([first.app.version, first.web.version, first.server.version], ['0.1.0', '0.1.0', '0.1.0']);
  assert.equal(first.web.tag, `0.1.0-${first.short}`);
  assert.deepEqual(tagAll(first), ['v0.1.0', 'server/v0.1.0', 'web/v0.1.0']);

  // a change to the site: the site and the app move, the server is untouched
  write('apps/web/page.tsx', 'b');
  commit('Restyle the hero');
  const site = plan({ cwd: repo });
  assert.equal(site.server, null, 'a site change never ships the server');
  assert.deepEqual([site.app.version, site.web.version, site.web.previous], ['0.1.1', '0.1.1', '0.1.0']);
  assert.equal(site.infra, false);
  tagAll(site);

  // a server change marked [minor]
  write('crates/bot/src/main.rs', 'b');
  commit('Close by percent [minor]');
  const server = plan({ cwd: repo });
  assert.equal(server.web, null);
  assert.deepEqual([server.server.version, server.app.version], ['0.2.0', '0.2.0']);
  tagAll(server);

  // docs only: nothing ships
  write('README.md', 'b');
  commit('Docs');
  assert.equal(plan({ cwd: repo }).release, false);

  // the manifest alone: a release with no new image
  write('deploy/k3s/pins.yaml', 'b');
  commit('More web replicas');
  const infra = plan({ cwd: repo });
  assert.deepEqual([infra.release, infra.infra, infra.web, infra.server, infra.app.version], [true, true, null, null, '0.2.1']);

  // forcing a part, and raising a floor
  write('apps/web/package.json', '{"version":"1.0.0"}');
  commit('Launch');
  const launch = plan({ cwd: repo, parts: 'all' });
  assert.deepEqual([launch.web.version, launch.server.version, launch.server.previous], ['1.0.0', '0.2.1', '0.2.0']);
});
