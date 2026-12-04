#!/usr/bin/env node
// Build a schema-shaped index.json by scanning module manifests.
//
// - walks --modules-dir (default: modules/) for module.toml
// - requires id, name, version, abi; os and arch are optional (assumed all if absent)
// - adds one asset per matching <asset-dir>/<id>-<version>-<os>-<arch>.tar.zst
// - provenance comes from module.toml, never invented; a missing table becomes
//   {"cleanroom": true} with a warning
//
// The output has an empty keys[]/signatures[] and a placeholder sequence; sign it
// with sign-index.mjs and bump the sequence before publishing.

import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';

import {
  MAX_ASSET_SIZE,
  addDaysIso,
  compareVersions,
  die,
  nowIso,
  parseToml,
  sha256File,
} from './lib.mjs';

const USAGE = `usage: node tools/repo/build-index.mjs [--modules-dir modules] [--asset-dir <dir>] [--out <file>]
       [--repo-id charlotte-official] [--repo-url https://modules.charlotte.dev]
       [--sequence 1]`;

const ALL_OS = ['windows', 'linux', 'macos'];
const ALL_ARCH = ['x86_64', 'aarch64'];
const REQUIRED_FIELDS = ['id', 'name', 'version', 'abi'];

function parseArgs(argv) {
  const args = {
    modulesDir: 'modules',
    assetDir: null,
    out: null,
    repoId: 'charlotte-official',
    repoUrl: 'https://modules.charlotte.dev',
    sequence: 1,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const value = () => {
      const next = argv[(i += 1)];
      if (next === undefined) die(`${arg} needs a value\n${USAGE}`);
      return next;
    };
    if (arg === '--modules-dir') args.modulesDir = value();
    else if (arg === '--asset-dir') args.assetDir = value();
    else if (arg === '--out') args.out = value();
    else if (arg === '--repo-id') args.repoId = value();
    else if (arg === '--repo-url') args.repoUrl = value();
    else if (arg === '--sequence') {
      const raw = value();
      if (!/^\d+$/.test(raw) || Number(raw) < 1) die('--sequence expects an integer >= 1');
      args.sequence = Number(raw);
    } else if (arg === '--help' || arg === '-h') {
      process.stdout.write(`${USAGE}\n`);
      process.exit(0);
    } else {
      die(`unknown argument ${arg}\n${USAGE}`);
    }
  }
  args.modulesDir = resolve(args.modulesDir);
  args.assetDir = resolve(args.assetDir ?? args.modulesDir);
  args.out = resolve(args.out ?? join(args.modulesDir, 'index.json'));
  return args;
}

function findManifests(dir) {
  const found = [];
  const walk = (current, depth) => {
    if (depth > 8) return;
    let entries;
    try {
      entries = readdirSync(current, { withFileTypes: true });
    } catch (error) {
      die(`cannot read ${current}: ${error.message}`, 1);
    }
    for (const entry of [...entries].sort((a, b) => a.name.localeCompare(b.name))) {
      if (entry.name.startsWith('.')) continue;
      const path = join(current, entry.name);
      if (entry.isDirectory()) {
        // Large asset/store trees never hold manifests worth publishing.
        if (['node_modules', 'wireframes', 'devices', 'target'].includes(entry.name)) continue;
        walk(path, depth + 1);
      } else if (entry.isFile() && entry.name === 'module.toml') {
        found.push(path);
      }
    }
  };
  walk(dir, 0);
  return found;
}

function requiredString(manifest, field, where) {
  const value = manifest[field];
  if (typeof value === 'string' && value.trim() !== '') return value.trim();
  die(`${where}: missing required field ${field}`, 1);
  return '';
}

function displayPath(path) {
  const rel = relative(process.cwd(), path);
  return rel.startsWith('..') ? path : rel;
}

function readManifest(path) {
  let manifest;
  try {
    manifest = parseToml(readFileSync(path, 'utf8'), displayPath(path));
  } catch (error) {
    die(`${error.message}`, 1);
  }
  const where = displayPath(path);
  const module = { id: requiredString(manifest, 'id', where), name: requiredString(manifest, 'name', where) };
  module.version = requiredString(manifest, 'version', where);

  const abi = manifest.abi;
  if (abi === undefined) die(`${where}: missing required field abi`, 1);
  if (!Number.isInteger(abi) || abi < 1) die(`${where}: field abi must be an integer >= 1`, 1);
  module.abi = abi;

  const list = (field) => {
    const raw = manifest[field];
    if (raw === undefined) return null;
    const values = Array.isArray(raw) ? raw : [raw];
    if (values.length === 0 || values.some((v) => typeof v !== 'string' || v.trim() === '')) {
      die(`${where}: field ${field} must be a non-empty string or array of strings`, 1);
    }
    return [...new Set(values.map((v) => v.trim()))];
  };

  const os = list('os');
  const arch = list('arch');
  module.os = os ?? ALL_OS;
  module.arch = arch ?? ALL_ARCH;

  for (const value of module.os) {
    if (!ALL_OS.includes(value)) die(`${where}: unsupported os ${JSON.stringify(value)} (allowed: ${ALL_OS.join(', ')})`, 1);
  }
  for (const value of module.arch) {
    if (!ALL_ARCH.includes(value)) die(`${where}: unsupported arch ${JSON.stringify(value)} (allowed: ${ALL_ARCH.join(', ')})`, 1);
  }

  const optionalString = (field) => (typeof manifest[field] === 'string' && manifest[field].trim() !== '') ? manifest[field].trim() : undefined;
  const summary = optionalString('summary');
  if (summary) module.summary = summary;
  const minCore = optionalString('min_core');
  if (minCore) module.min_core = minCore;
  const homepage = optionalString('homepage');
  if (homepage) module.homepage = homepage;
  const license = optionalString('license');
  if (license) module.license = license;
  else {
    process.stderr.write(`warning: ${where}: missing license, using "UNLICENSED"\n`);
    module.license = 'UNLICENSED';
  }
  if (Array.isArray(manifest.capabilities)) {
    module.capabilities = manifest.capabilities.filter((c) => typeof c === 'string');
  }
  if (manifest.deprecated === true) module.deprecated = true;

  const provenance = manifest.provenance;
  if (provenance && typeof provenance === 'object' && !Array.isArray(provenance)) {
    module.provenance = provenance;
  } else {
    process.stderr.write(`warning: ${where}: no provenance table, emitting {"cleanroom": true}\n`);
    module.provenance = { cleanroom: true };
  }
  if (typeof module.provenance.cleanroom !== 'boolean') {
    die(`${where}: provenance.cleanroom must be a boolean`, 1);
  }

  if (!os) process.stderr.write(`warning: ${where}: no os declared, assuming ${ALL_OS.join(', ')}\n`);
  if (!arch) process.stderr.write(`warning: ${where}: no arch declared, assuming ${ALL_ARCH.join(', ')}\n`);

  return module;
}

function collectModules(modulesDir) {
  const byId = new Map();
  for (const path of findManifests(modulesDir)) {
    const module = readManifest(path);
    const existing = byId.get(module.id);
    if (!existing) {
      byId.set(module.id, { module, path });
      continue;
    }
    const winner = compareVersions(module.version, existing.module.version) > 0 ? { module, path } : existing;
    const loser = winner === existing ? path : existing.path;
    process.stderr.write(`warning: duplicate module id ${module.id}; keeping ${winner.module.version}, ignoring ${loser}\n`);
    byId.set(module.id, winner);
  }
  return [...byId.values()].sort((a, b) => a.module.id.localeCompare(b.module.id));
}

function collectAssets(module, assetDir, repoUrl) {
  const assets = [];
  for (const os of [...module.os].sort()) {
    for (const arch of [...module.arch].sort()) {
      const file = `${module.id}-${module.version}-${os}-${arch}.tar.zst`;
      const path = join(assetDir, file);
      if (!existsSync(path)) continue;
      const stat = statSync(path);
      if (!stat.isFile()) continue;
      if (stat.size < 1 || stat.size > MAX_ASSET_SIZE) {
        die(`${path}: size ${stat.size} outside 1..${MAX_ASSET_SIZE}`, 1);
      }
      assets.push({
        os,
        arch,
        url: `${repoUrl.replace(/\/+$/, '')}/${module.id}/${module.version}/${file}`,
        size: stat.size,
        sha256: sha256File(path),
        // Asset signatures are produced separately over the exact tarball bytes.
        signature: '',
      });
    }
  }
  return assets;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (!existsSync(args.modulesDir)) die(`modules dir not found: ${args.modulesDir}`, 1);

  const modules = [];
  const abis = new Set();
  let skipped = 0;

  for (const { module, path } of collectModules(args.modulesDir)) {
    const assets = collectAssets(module, args.assetDir, args.repoUrl);
    if (assets.length === 0) {
      process.stderr.write(`warning: ${displayPath(path)}: no matching tarball in ${args.assetDir}, module omitted\n`);
      skipped += 1;
      continue;
    }
    module.assets = assets;
    modules.push(module);
    abis.add(module.abi);
  }

  const generated = nowIso();
  const index = {
    schema_version: 1,
    repo: { id: args.repoId, url: args.repoUrl.replace(/\/+$/, '') },
    sequence: args.sequence,
    generated,
    expires: addDaysIso(new Date(generated), 7),
    core: { min: '0.1.0', abi: [...abis].sort((a, b) => a - b) },
    // Placeholders: signing fills signatures[], publishing pins keys[].
    keys: [],
    signatures: [],
    modules,
  };
  if (abis.size === 0) index.core.abi = [1];

  try {
    mkdirSync(dirname(args.out), { recursive: true });
    writeFileSync(args.out, `${JSON.stringify(index, null, 2)}\n`);
  } catch (error) {
    die(`cannot write ${args.out}: ${error.message}`, 1);
  }

  process.stdout.write(
    `wrote ${args.out} (${modules.length} module(s), ${skipped} skipped, sequence ${index.sequence}, ${index.core.abi.length} abi)\n`,
  );
}

main();
