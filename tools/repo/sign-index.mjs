#!/usr/bin/env node
// Detached Ed25519 signature over the exact bytes of index.json.
// Writes <index>.json.sig as {"key_id": "...", "signature": "<base64>"}.
//
// The file is read as a Buffer and never re-serialized. Re-formatting the JSON
// after signing invalidates the signature by design.

import { sign } from 'node:crypto';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { die, loadPrivateKey, publicRawFromPrivate } from './lib.mjs';

const USAGE = `usage: node tools/repo/sign-index.mjs --index <index.json> --key <private-key.pem> --key-id <id> [--out <index.json.sig>]`;

function parseArgs(argv) {
  const args = { index: null, key: null, keyId: null, out: null };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const value = () => {
      const next = argv[(i += 1)];
      if (next === undefined) die(`${arg} needs a value\n${USAGE}`);
      return next;
    };
    if (arg === '--index') args.index = value();
    else if (arg === '--key') args.key = value();
    else if (arg === '--key-id') args.keyId = value();
    else if (arg === '--out') args.out = value();
    else if (arg === '--help' || arg === '-h') {
      process.stdout.write(`${USAGE}\n`);
      process.exit(0);
    } else {
      die(`unknown argument ${arg}\n${USAGE}`);
    }
  }
  if (!args.index) die(`--index is required\n${USAGE}`);
  if (!args.key) die(`--key is required\n${USAGE}`);
  if (!args.keyId) die(`--key-id is required\n${USAGE}`);
  return args;
}

const args = parseArgs(process.argv.slice(2));
const indexPath = resolve(args.index);

if (!existsSync(indexPath)) die(`index not found: ${indexPath}`);

const bytes = readFileSync(indexPath); // exact bytes; do not parse-and-dump
const privateKey = loadPrivateKey(resolve(args.key));
const signature = sign(null, bytes, privateKey).toString('base64');

// Safety net: if the index already lists this key id, the signing key must match it.
let parsed;
try {
  parsed = JSON.parse(bytes.toString('utf8'));
} catch {
  parsed = null;
}
if (parsed && Array.isArray(parsed.keys)) {
  const listed = parsed.keys.find((entry) => entry && entry.id === args.keyId);
  if (listed) {
    const derived = publicRawFromPrivate(privateKey).toString('base64');
    if (listed.public_key !== derived) {
      die(`key mismatch: index lists ${args.keyId} with a different public key`, 1);
    }
  }
}

const outPath = resolve(args.out ?? `${indexPath}.sig`);
const payload = `${JSON.stringify({ key_id: args.keyId, signature }, null, 2)}\n`;
try {
  writeFileSync(outPath, payload);
} catch (error) {
  die(`cannot write ${outPath}: ${error.message}`, 1);
}

process.stdout.write(`signed ${indexPath} -> ${outPath} (key ${args.keyId}, ${bytes.length} bytes)\n`);
