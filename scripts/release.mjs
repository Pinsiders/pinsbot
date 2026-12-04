#!/usr/bin/env node
// PINS versioning: one version for each part and one for the whole app, all from git tags.
//
//   server  crates/, Cargo.toml, Cargo.lock, deploy/server.Dockerfile     tags server/vX.Y.Z
//   web     apps/web/, the pnpm workspace files, deploy/web.Dockerfile     tags web/vX.Y.Z
//   app     the whole of PINS: moves whenever a part ships, or the k3s    tags vX.Y.Z
//           manifest (deploy/k3s/) changes                                (a GitHub release)
//
// A part is released when its own files changed since its last tag, so a change to the site
// ships only the site and never restarts the bot. It moves a patch by default; a commit in
// the range that says [minor] or [major] (or BREAKING CHANGE) moves it further. The version in
// a part's manifest (Cargo.toml's workspace version, apps/web/package.json, and the root
// package.json for the app) is a floor: raise it to jump, e.g. to 1.0.0 for the launch. With no
// tag yet, a part starts at its manifest's version. CI tags a release only once it is live.
//
//   node scripts/release.mjs plan [--parts auto|all|web|server|web,server] [--bump auto|patch|minor|major]
//                                 [--base <ref>] [--out plan.json] [--github]
//   node scripts/release.mjs notes --plan plan.json     release notes, Markdown
//   node scripts/release.mjs tag --plan plan.json       creates the release's tags at HEAD
//
// --base <ref> (pull requests): which parts changed since <ref>, to choose the checks to run.

import { execFileSync } from 'node:child_process';
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const PARTS = {
  server: { prefix: 'server/v', manifest: 'Cargo.toml', paths: ['crates', 'Cargo.toml', 'Cargo.lock', 'deploy/server.Dockerfile'] },
  web: {
    prefix: 'web/v',
    manifest: 'apps/web/package.json',
    paths: ['apps/web', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'deploy/web.Dockerfile', 'tools/xcheck/package.json'],
  },
};
export const APP = { prefix: 'v', manifest: 'package.json' };
/** The cluster's manifest: a change to it ships a release of the app with no new image. */
export const INFRA = ['deploy/k3s'];
export const LEVELS = ['patch', 'minor', 'major'];

// -- versions ------------------------------------------------------------------------------

export function parse(v) {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(String(v ?? '').trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

export function compare(a, b) {
  const x = parse(a);
  const y = parse(b);
  if (!x || !y) throw new Error(`not a version: ${x ? b : a}`);
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] - y[i];
  return 0;
}

export const newer = (a, b) => (compare(a, b) >= 0 ? a : b);

export function bump(v, level) {
  const [major, minor, patch] = parse(v) ?? [];
  if (major === undefined) throw new Error(`not a version: ${v}`);
  if (level === 'major') return `${major + 1}.0.0`;
  if (level === 'minor') return `${major}.${minor + 1}.0`;
  if (level === 'patch') return `${major}.${minor}.${patch + 1}`;
  throw new Error(`not a bump: ${level}`);
}

export const higher = (a, b) => (LEVELS.indexOf(a) >= LEVELS.indexOf(b) ? a : b);

/** How far the commit messages ask a release to move: patch unless one says otherwise. */
export function levelOf(messages) {
  let level = 'patch';
  for (const m of messages) {
    if (/\[major\]|BREAKING[ -]CHANGE/i.test(m)) return 'major';
    if (/\[minor\]/i.test(m)) level = 'minor';
  }
  return level;
}

/** The next version: the last one moved by `level`, never below the manifest's floor. */
export function next(last, level, floor) {
  if (!last) return floor;
  return newer(bump(last, level), floor);
}

// -- the repository ------------------------------------------------------------------------

function git(cwd, args, { quiet = false } = {}) {
  return execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', quiet ? 'ignore' : 'inherit'] }).trim();
}

/** The newest version tagged with `prefix` on HEAD's history, or null. */
export function lastTag(cwd, prefix) {
  const versions = git(cwd, ['tag', '--list', `${prefix}*`, '--merged', 'HEAD'])
    .split('\n')
    .filter(Boolean)
    .map((tag) => ({ tag, version: tag.slice(prefix.length) }))
    .filter((t) => parse(t.version));
  return versions.reduce((best, t) => (!best || compare(t.version, best.version) > 0 ? t : best), null);
}

export function changedSince(cwd, ref, paths) {
  if (!ref) return true;
  try {
    git(cwd, ['diff', '--quiet', ref, 'HEAD', '--', ...paths], { quiet: true });
    return false;
  } catch {
    return true;
  }
}

function messagesSince(cwd, ref, paths) {
  const range = ref ? `${ref}..HEAD` : 'HEAD';
  return git(cwd, ['log', '--format=%B%x1e', range, '--', ...paths])
    .split('\x1e')
    .map((m) => m.trim())
    .filter(Boolean);
}

export function manifestVersion(cwd, file) {
  const text = readFileSync(path.join(cwd, file), 'utf8');
  const v = file.endsWith('.json')
    ? JSON.parse(text).version
    : /\[workspace\.package\][^[]*?\bversion\s*=\s*"([^"]+)"/s.exec(text)?.[1] ?? /^version\s*=\s*"([^"]+)"/m.exec(text)?.[1];
  if (!parse(v)) throw new Error(`${file} has no x.y.z version`);
  return v;
}

// -- the plan ------------------------------------------------------------------------------

/**
 * What a release would ship from HEAD: each part's next version when its files changed since
 * its last tag (or when forced), the app's next version, and whether there is anything to ship.
 */
export function plan({ cwd = process.cwd(), parts = 'auto', bumpTo = 'auto', base = null } = {}) {
  const sha = git(cwd, ['rev-parse', 'HEAD']);
  const short = sha.slice(0, 7);
  const forced = parts === 'all' ? Object.keys(PARTS) : parts === 'auto' ? [] : parts.split(',').map((p) => p.trim());
  for (const p of forced) if (!PARTS[p]) throw new Error(`no part called ${p}`);
  if (bumpTo !== 'auto' && !LEVELS.includes(bumpTo)) throw new Error(`not a bump: ${bumpTo}`);

  const result = { sha, short, release: false, infra: false, app: null, current: {} };
  let appLevel = null;
  for (const [name, part] of Object.entries(PARTS)) {
    const last = lastTag(cwd, part.prefix);
    result.current[name] = last?.version ?? null;
    const since = base ?? last?.tag ?? null;
    const changed = forced.includes(name) || changedSince(cwd, since, part.paths);
    if (!changed) {
      result[name] = null;
      continue;
    }
    const level = bumpTo !== 'auto' ? bumpTo : levelOf(messagesSince(cwd, last?.tag, part.paths));
    const version = next(last?.version ?? null, level, manifestVersion(cwd, part.manifest));
    result[name] = { version, previous: last?.version ?? null, level, tag: `${version}-${short}` };
    appLevel = appLevel ? higher(appLevel, level) : level;
  }

  const lastApp = lastTag(cwd, APP.prefix);
  result.current.app = lastApp?.version ?? null;
  result.infra = changedSince(cwd, base ?? lastApp?.tag ?? null, INFRA);
  result.release = Boolean(appLevel) || result.infra;
  if (result.release) {
    const level = bumpTo !== 'auto' ? bumpTo : (appLevel ?? 'patch');
    result.app = { version: next(lastApp?.version ?? null, level, manifestVersion(cwd, APP.manifest)), previous: lastApp?.version ?? null, level };
  }
  return result;
}

/** Release notes: what each part is now, then the commits since the app's last release. */
export function notes(p, { cwd = process.cwd() } = {}) {
  const lines = [`## PINS ${p.app.version}`, ''];
  for (const name of Object.keys(PARTS)) {
    const part = p[name];
    lines.push(part ? `- **${name} ${part.version}**${part.previous ? ` (was ${part.previous})` : ' (first release)'}` : `- ${name} ${p.current[name] ?? 'not released yet'}, unchanged`);
  }
  if (p.infra) lines.push('- the k3s manifest changed');
  const range = p.app.previous ? `v${p.app.previous}..${p.sha}` : p.sha;
  const commits = git(cwd, ['log', '--no-merges', '--format=- %s (%h)', range]).split('\n').filter(Boolean);
  if (commits.length) lines.push('', '### Changes', '', ...commits.slice(0, 60));
  if (commits.length > 60) lines.push(`- and ${commits.length - 60} more`);
  return `${lines.join('\n')}\n`;
}

/** Tags the release at HEAD: the app and each part shipped. Returns the tag names. */
export function tag(p, { cwd = process.cwd() } = {}) {
  const tags = [[`${APP.prefix}${p.app.version}`, `PINS ${p.app.version}`]];
  for (const [name, part] of Object.entries(PARTS)) if (p[name]) tags.push([`${part.prefix}${p[name].version}`, `PINS ${name} ${p[name].version}`]);
  for (const [name, message] of tags) git(cwd, ['tag', '-a', name, '-m', message, p.sha]);
  return tags.map(([name]) => name);
}

// -- the command line ----------------------------------------------------------------------

function option(args, name, fallback) {
  const i = args.indexOf(`--${name}`);
  return i === -1 ? fallback : args[i + 1];
}

function main(args) {
  const [command] = args;
  if (command === 'plan') {
    const p = plan({ parts: option(args, 'parts', 'auto'), bumpTo: option(args, 'bump', 'auto'), base: option(args, 'base', null) });
    const json = JSON.stringify(p, null, 2);
    const out = option(args, 'out', null);
    if (out) writeFileSync(out, `${json}\n`);
    if (args.includes('--github') && process.env.GITHUB_OUTPUT) {
      const o = {
        release: p.release,
        infra: p.infra,
        web: Boolean(p.web),
        server: Boolean(p.server),
        app_version: p.app?.version ?? '',
        web_version: p.web?.version ?? '',
        web_tag: p.web?.tag ?? '',
        server_version: p.server?.version ?? '',
        server_tag: p.server?.tag ?? '',
        short: p.short,
      };
      appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(o).map(([k, v]) => `${k}=${v}\n`).join(''));
    }
    console.log(json);
    return;
  }
  if (command === 'notes' || command === 'tag') {
    const file = option(args, 'plan', null);
    if (!file) throw new Error(`${command} needs --plan plan.json`);
    const p = JSON.parse(readFileSync(file, 'utf8'));
    if (!p.release) throw new Error('this plan ships nothing');
    if (command === 'notes') process.stdout.write(notes(p));
    else console.log(tag(p).join('\n'));
    return;
  }
  throw new Error('usage: release.mjs plan|notes|tag (see the top of the file)');
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(`release: ${e.message}`);
    process.exit(1);
  }
}
