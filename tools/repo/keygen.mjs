#!/usr/bin/env node
// Generate an Ed25519 signing keypair for a module repository.
// stdout: base64 of the raw 32-byte public key (the value for keys[].public_key).
// --out:  path for the PKCS#8 private key PEM. Refuses to overwrite.

import { generateKeyPairSync } from 'node:crypto';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

import { die, rawPublicKeyFromSpki } from './lib.mjs';

const USAGE = `usage: node tools/repo/keygen.mjs --out <private-key.pem>`;

function parseArgs(argv) {
  const args = { out: null };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--out') {
      args.out = argv[(i += 1)];
      if (!args.out) die(`--out needs a path\n${USAGE}`);
    } else if (arg === '--help' || arg === '-h') {
      process.stdout.write(`${USAGE}\n`);
      process.exit(0);
    } else {
      die(`unknown argument ${arg}\n${USAGE}`);
    }
  }
  if (!args.out) die(`--out is required\n${USAGE}`);
  return args;
}

const { out } = parseArgs(process.argv.slice(2));
const target = resolve(out);

if (existsSync(target)) {
  process.stderr.write(`error: refusing to overwrite ${target}\n`);
  process.exit(1);
}

const { publicKey, privateKey } = generateKeyPairSync('ed25519');
const raw = rawPublicKeyFromSpki(publicKey.export({ type: 'spki', format: 'der' }));
const pem = privateKey.export({ type: 'pkcs8', format: 'pem' });

mkdirSync(dirname(target), { recursive: true, mode: 0o700 });
try {
  writeFileSync(target, pem, { mode: 0o600, flag: 'wx' });
} catch (error) {
  die(`cannot write ${target}: ${error.message}`, 1);
}

process.stdout.write(`${raw.toString('base64')}\n`);
