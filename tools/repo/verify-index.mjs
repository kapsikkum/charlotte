#!/usr/bin/env node
// Verify a module-repository index against pinned Ed25519 public keys, and
// optionally a downloaded asset.
//
// Exit 0 = verified, 1 = verification failure, 2 = usage error.
// One line per failure on stderr. No stack traces.

import { verify } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';

import {
  MAX_ASSET_SIZE,
  REPO_ID_RE,
  SHA256_RE,
  decodeBase64,
  die,
  isIsoDateTime,
  publicKeyFromRaw,
  sha256,
  UsageError,
} from './lib.mjs';

const USAGE = `usage: node tools/repo/verify-index.mjs --index <index.json> --key <id=base64> [--key ...]
       [--sig <index.json.sig>] [--min-sequence <n>] [--allow-expired]
       [--repo-id <id>]
       [--asset <file> --sha256 <hex> [--size <bytes>]]
       [--asset <file> --sha256 <hex> [--size <bytes>]] ...`;

function parseArgs(argv) {
  const args = {
    index: null,
    sig: null,
    keys: new Map(),
    minSequence: null,
    allowExpired: false,
    repoId: null,
    assets: [],
  };
  let currentAsset = null;
  const value = (flag, i, list) => {
    const next = list[i + 1];
    if (next === undefined) die(`${flag} needs a value\n${USAGE}`);
    return next;
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--index') {
      args.index = value(arg, i, argv);
      i += 1;
    } else if (arg === '--sig') {
      args.sig = value(arg, i, argv);
      i += 1;
    } else if (arg === '--key') {
      const raw = value(arg, i, argv);
      i += 1;
      const eq = raw.indexOf('=');
      if (eq <= 0) die(`--key expects id=base64\n${USAGE}`);
      const id = raw.slice(0, eq);
      const bytes = safeDecode(raw.slice(eq + 1), `--key ${id}`);
      if (bytes.length !== 32) die(`--key ${id}: public key must be 32 bytes, got ${bytes.length}`);
      if (args.keys.has(id)) die(`--key ${id} given twice\n${USAGE}`);
      args.keys.set(id, bytes);
    } else if (arg === '--min-sequence') {
      const raw = value(arg, i, argv);
      i += 1;
      if (!/^\d+$/.test(raw)) die(`--min-sequence expects a non-negative integer\n${USAGE}`);
      args.minSequence = Number(raw);
    } else if (arg === '--allow-expired') {
      args.allowExpired = true;
    } else if (arg === '--repo-id') {
      args.repoId = value(arg, i, argv);
      i += 1;
    } else if (arg === '--asset') {
      currentAsset = { file: value(arg, i, argv), sha256: null, size: null };
      args.assets.push(currentAsset);
      i += 1;
    } else if (arg === '--sha256') {
      if (!currentAsset) die(`--sha256 must follow --asset\n${USAGE}`);
      currentAsset.sha256 = value(arg, i, argv);
      i += 1;
    } else if (arg === '--size') {
      if (!currentAsset) die(`--size must follow --asset\n${USAGE}`);
      const raw = value(arg, i, argv);
      i += 1;
      if (!/^\d+$/.test(raw)) die(`--size expects a non-negative integer\n${USAGE}`);
      currentAsset.size = Number(raw);
    } else if (arg === '--help' || arg === '-h') {
      process.stdout.write(`${USAGE}\n`);
      process.exit(0);
    } else if (arg.startsWith('-')) {
      die(`unknown argument ${arg}\n${USAGE}`);
    } else if (!args.index) {
      args.index = arg;
    } else {
      die(`unexpected argument ${arg}\n${USAGE}`);
    }
  }

  if (!args.index) die(`--index is required\n${USAGE}`);
  if (args.keys.size === 0) die(`at least one --key is required\n${USAGE}`);
  for (const asset of args.assets) {
    if (!asset.sha256) die(`--asset ${asset.file} needs --sha256\n${USAGE}`);
    if (!SHA256_RE.test(asset.sha256)) die(`--sha256 expects 64 lowercase hex characters\n${USAGE}`);
  }
  return args;
}

function safeDecode(value, what) {
  try {
    return decodeBase64(value, what);
  } catch (error) {
    if (error instanceof UsageError) die(error.message);
    throw error;
  }
}

/** Decode inside the verifier: bad data is a verification failure, not usage. */
function decodeOrNull(value, what, addFailure) {
  try {
    return decodeBase64(value, what);
  } catch (error) {
    addFailure(`${what}: ${error.message}`);
    return null;
  }
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const failures = [];
  const addFailure = (message) => failures.push(message);

  const indexPath = resolve(args.index);
  if (!existsSync(indexPath)) die(`index not found: ${indexPath}`, 1);

  let bytes;
  try {
    bytes = readFileSync(indexPath); // exact bytes, never re-serialized
  } catch (error) {
    die(`index ${indexPath}: cannot read: ${error.message}`, 1);
  }
  let index;
  try {
    index = JSON.parse(bytes.toString('utf8'));
  } catch (error) {
    die(`index ${indexPath}: invalid JSON: ${error.message}`, 1);
  }
  if (index === null || typeof index !== 'object' || Array.isArray(index)) {
    die(`index ${indexPath}: not a JSON object`, 1);
  }

  checkSignature(index, bytes, args, addFailure);
  checkFields(index, args, addFailure);
  checkAssets(args.assets, addFailure);

  if (failures.length > 0) {
    for (const message of failures) process.stderr.write(`${message}\n`);
    process.stderr.write(`verification failed: ${failures.length} problem(s)\n`);
    process.exit(1);
  }

  const modules = Array.isArray(index.modules) ? index.modules.length : 0;
  process.stdout.write(`ok ${indexPath} (sequence ${index.sequence}, ${modules} module(s))\n`);
}

function checkSignature(index, bytes, args, addFailure) {
  const sigPath = resolve(args.sig ?? `${args.index}.sig`);
  let signatures = null;

  if (existsSync(sigPath)) {
    let parsed;
    try {
      parsed = JSON.parse(readFileSync(sigPath).toString('utf8'));
    } catch (error) {
      addFailure(`signature ${sigPath}: invalid JSON: ${error.message}`);
      return;
    }
    signatures = Array.isArray(parsed?.signatures) ? parsed.signatures : [parsed];
  } else if (Array.isArray(index.signatures)) {
    signatures = index.signatures;
  }

  if (!signatures || signatures.length === 0) {
    addFailure(`signature ${sigPath}: missing (no detached signature and no signatures[])`);
    return;
  }

  const listedKeys = new Map();
  if (Array.isArray(index.keys)) {
    for (const entry of index.keys) {
      if (entry && typeof entry.id === 'string') listedKeys.set(entry.id, entry);
    }
  }

  let pinnedVerified = 0;
  for (const entry of signatures) {
    if (!entry || typeof entry !== 'object') {
      addFailure(`signature ${sigPath}: malformed entry`);
      continue;
    }
    const keyId = entry.key_id;
    const signature = entry.signature;
    if (typeof keyId !== 'string' || keyId.length === 0) {
      addFailure(`signature ${sigPath}: missing key_id`);
      continue;
    }
    if (typeof signature !== 'string' || signature.length === 0) {
      addFailure(`signature ${sigPath}: missing signature for key ${keyId}`);
      continue;
    }

    const listed = listedKeys.get(keyId);
    if (!listed) {
      addFailure(`signature ${sigPath}: key ${keyId} is not listed in index.keys[]`);
      continue;
    }
    if (listed.revoked === true) {
      addFailure(`signature ${sigPath}: key ${keyId} is revoked`);
      continue;
    }

    const pinned = args.keys.get(keyId);
    const listedRaw = decodeOrNull(
      typeof listed.public_key === 'string' ? listed.public_key : '',
      `index.keys[${keyId}].public_key`,
      addFailure,
    );
    if (!listedRaw) continue;
    if (listedRaw.length !== 32) {
      addFailure(`index.keys[${keyId}]: public_key must be 32 raw bytes`);
      continue;
    }
    if (pinned && pinned.toString('base64') !== listedRaw.toString('base64')) {
      addFailure(`index.keys[${keyId}]: public key does not match the pinned key`);
      continue;
    }

    const sigBytes = decodeOrNull(signature, `signature ${keyId}`, addFailure);
    if (!sigBytes) continue;
    let good = false;
    try {
      good = verify(null, bytes, publicKeyFromRaw(listedRaw), sigBytes);
    } catch {
      good = false;
    }
    if (!good) {
      addFailure(`signature ${sigPath}: bad signature for key ${keyId}`);
      continue;
    }
    if (pinned) pinnedVerified += 1;
  }

  if (pinnedVerified === 0) {
    args.keys.forEach((_, id) => {
      addFailure(`no valid signature from pinned key ${id}`);
    });
  }
}

function checkFields(index, args, addFailure) {
  if (index.schema_version !== 1) {
    addFailure(`schema_version: expected 1, got ${JSON.stringify(index.schema_version)}`);
  }

  const repo = index.repo;
  if (repo === null || typeof repo !== 'object' || Array.isArray(repo)) {
    addFailure('repo: missing or not an object');
  } else {
    if (typeof repo.id !== 'string' || repo.id.length === 0) {
      addFailure('repo.id: missing or empty');
    } else if (!REPO_ID_RE.test(repo.id)) {
      addFailure(`repo.id: invalid format ${JSON.stringify(repo.id)}`);
    }
    if (typeof repo.url !== 'string' || repo.url.length === 0) {
      addFailure('repo.url: missing or empty');
    }
  }
  if (args.repoId && repo && repo.id !== args.repoId) {
    addFailure(`repo.id: expected ${args.repoId}, got ${JSON.stringify(repo?.id)}`);
  }

  if (!Number.isInteger(index.sequence) || index.sequence < 1) {
    addFailure(`sequence: expected an integer >= 1, got ${JSON.stringify(index.sequence)}`);
  } else if (args.minSequence !== null && index.sequence < args.minSequence) {
    addFailure(`sequence: ${index.sequence} is below the pinned minimum ${args.minSequence} (rollback)`);
  }

  const generatedOk = isIsoDateTime(index.generated);
  if (!generatedOk) addFailure(`generated: expected an ISO-8601 date-time, got ${JSON.stringify(index.generated)}`);

  if (!isIsoDateTime(index.expires)) {
    addFailure(`expires: expected an ISO-8601 date-time, got ${JSON.stringify(index.expires)}`);
  } else if (Date.parse(index.expires) <= Date.now()) {
    if (args.allowExpired) {
      process.stderr.write(`warning: index expired at ${index.expires} (allowed by --allow-expired)\n`);
    } else {
      addFailure(`expires: index expired at ${index.expires}`);
    }
  }

  if (!Array.isArray(index.modules)) {
    addFailure('modules: missing or not an array');
    return;
  }

  for (const [moduleIndex, module] of index.modules.entries()) {
    const label = module && typeof module.id === 'string' && module.id ? module.id : `modules[${moduleIndex}]`;
    if (!module || typeof module !== 'object' || Array.isArray(module)) {
      addFailure(`${label}: not an object`);
      continue;
    }
    if (typeof module.id !== 'string' || module.id.length === 0) {
      addFailure(`${label}: missing or empty id`);
    }
    if (!Array.isArray(module.assets) || module.assets.length === 0) {
      addFailure(`${label}: assets must be a non-empty array`);
      continue;
    }
    for (const [assetIndex, asset] of module.assets.entries()) {
      const assetLabel = `${label}.assets[${assetIndex}]`;
      if (!asset || typeof asset !== 'object' || Array.isArray(asset)) {
        addFailure(`${assetLabel}: not an object`);
        continue;
      }
      if (typeof asset.sha256 !== 'string' || !SHA256_RE.test(asset.sha256)) {
        addFailure(`${assetLabel}.sha256: expected 64 lowercase hex characters`);
      }
      if (!Number.isInteger(asset.size) || asset.size < 1 || asset.size > MAX_ASSET_SIZE) {
        addFailure(`${assetLabel}.size: expected an integer 1..${MAX_ASSET_SIZE}, got ${JSON.stringify(asset.size)}`);
      }
    }
  }
}

function checkAssets(assets, addFailure) {
  for (const asset of assets) {
    const path = resolve(asset.file);
    if (!existsSync(path)) {
      addFailure(`asset ${path}: not found`);
      continue;
    }
    let bytes;
    try {
      bytes = readFileSync(path);
    } catch (error) {
      addFailure(`asset ${path}: cannot read: ${error.message}`);
      continue;
    }
    const actualSize = bytes.length;
    if (asset.size !== null && actualSize !== asset.size) {
      addFailure(`asset ${path}: size ${actualSize} != expected ${asset.size}`);
    }
    if (actualSize < 1 || actualSize > MAX_ASSET_SIZE) {
      addFailure(`asset ${path}: size ${actualSize} outside 1..${MAX_ASSET_SIZE}`);
    }
    const digest = sha256(bytes);
    if (digest !== asset.sha256) {
      addFailure(`asset ${path}: sha256 ${digest} != expected ${asset.sha256}`);
    }
  }
}

main();
