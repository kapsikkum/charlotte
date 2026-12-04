// Shared helpers for the module-repository tooling.
// Stdlib only: node:crypto, node:fs. No network, no telemetry.

import { createHash, createPrivateKey, createPublicKey } from 'node:crypto';
import { readFileSync } from 'node:fs';

export const MAX_ASSET_SIZE = 134217728; // 128 MiB, matches the schema and client cap.
export const SHA256_RE = /^[a-f0-9]{64}$/;
export const REPO_ID_RE = /^[a-z0-9][a-z0-9.-]{2,63}$/;
export const KEY_ID_RE = /^[a-z0-9][a-z0-9-]{2,31}$/;

// Ed25519 SPKI prefix; appending the raw 32-byte key yields a valid SPKI DER key.
const SPKI_ED25519_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

export class UsageError extends Error {}

export function die(message, code = 2) {
  process.stderr.write(`error: ${message}\n`);
  process.exit(code);
}

export function fail(message) {
  process.stderr.write(`${message}\n`);
}

export function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

export function sha256File(path) {
  return sha256(readFileSync(path));
}

export function decodeBase64(value, what = 'value') {
  if (typeof value !== 'string' || !/^[A-Za-z0-9+/]+={0,2}$/.test(value.trim())) {
    throw new UsageError(`${what}: not valid base64`);
  }
  const trimmed = value.trim();
  const bytes = Buffer.from(trimmed, 'base64');
  // Reject non-canonical padding and garbage that Buffer.from silently tolerates.
  if (bytes.toString('base64') !== trimmed) {
    throw new UsageError(`${what}: not valid base64`);
  }
  return bytes;
}

export function rawPublicKeyFromSpki(spkiDer) {
  if (spkiDer.length < 32) throw new Error('SPKI public key too short');
  return spkiDer.subarray(spkiDer.length - 32);
}

export function publicKeyFromRaw(raw32) {
  if (!Buffer.isBuffer(raw32) || raw32.length !== 32) {
    throw new UsageError('public key must be exactly 32 raw bytes');
  }
  return createPublicKey({
    key: Buffer.concat([SPKI_ED25519_PREFIX, raw32]),
    format: 'der',
    type: 'spki',
  });
}

export function loadPrivateKey(path) {
  const pem = readFileSync(path, 'utf8');
  const key = createPrivateKey(pem);
  if (key.asymmetricKeyType !== 'ed25519') {
    throw new UsageError(`${path}: not an Ed25519 private key`);
  }
  return key;
}

export function publicRawFromPrivate(privateKey) {
  const spki = createPublicKey(privateKey).export({ type: 'spki', format: 'der' });
  return rawPublicKeyFromSpki(spki);
}

export function nowIso() {
  return new Date().toISOString().replace(/\.\d{3}Z$/, 'Z');
}

export function addDaysIso(date, days) {
  return new Date(date.getTime() + days * 86400000).toISOString().replace(/\.\d{3}Z$/, 'Z');
}

export function isIsoDateTime(value) {
  if (typeof value !== 'string') return false;
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/.test(value)) return false;
  return !Number.isNaN(Date.parse(value));
}

/** Compare dotted versions numerically; a missing/invalid version sorts lowest. */
export function compareVersions(a, b) {
  const parse = (v) => String(v ?? '').split('-')[0].split('.').map((p) => Number(p));
  const left = parse(a);
  const right = parse(b);
  const len = Math.max(left.length, right.length);
  for (let i = 0; i < len; i += 1) {
    const l = Number.isFinite(left[i]) ? left[i] : -1;
    const r = Number.isFinite(right[i]) ? right[i] : -1;
    if (l !== r) return l < r ? -1 : 1;
  }
  return 0;
}

// --- minimal TOML reader ---------------------------------------------------
// Supports the subset `module.toml` needs: comments, bare/quoted keys, dotted
// keys, [tables], [[array tables]] (rejected), strings, integers, floats,
// booleans, arrays and inline tables. Anything else fails loudly.

function stripComment(line) {
  let quote = null;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (quote) {
      if (quote === '"' && ch === '\\') {
        i += 1;
      } else if (ch === quote) {
        quote = null;
      }
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '#') {
      return line.slice(0, i);
    }
  }
  return line;
}

function splitTopLevel(text, separator) {
  const parts = [];
  let depth = 0;
  let quote = null;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (quote) {
      if (quote === '"' && ch === '\\') i += 1;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === '[' || ch === '{') {
      depth += 1;
    } else if (ch === ']' || ch === '}') {
      depth -= 1;
    } else if (ch === separator && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

function valueIsComplete(text) {
  let depth = 0;
  let quote = null;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (quote) {
      if (quote === '"' && ch === '\\') i += 1;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '[' || ch === '{') depth += 1;
    else if (ch === ']' || ch === '}') depth -= 1;
  }
  return depth === 0 && quote === null;
}

function parseString(text, where) {
  const quote = text[0];
  if (text.length < 2 || text[text.length - 1] !== quote) {
    throw new Error(`${where}: unterminated string`);
  }
  const body = text.slice(1, -1);
  if (quote === "'") return body;
  return body.replace(/\\(u[0-9a-fA-F]{4}|.)/g, (_, esc) => {
    switch (esc[0]) {
      case 'n': return '\n';
      case 't': return '\t';
      case 'r': return '\r';
      case '"': return '"';
      case '\\': return '\\';
      case 'u': return String.fromCharCode(parseInt(esc.slice(1), 16));
      default: throw new Error(`${where}: bad escape \\${esc}`);
    }
  });
}

function parseKeyName(text, where) {
  const key = text.trim();
  if (!key) throw new Error(`${where}: empty key`);
  if ((key[0] === '"' && key.at(-1) === '"') || (key[0] === "'" && key.at(-1) === "'")) {
    return parseString(key, where);
  }
  if (!/^[A-Za-z0-9_-]+(\s*\.\s*[A-Za-z0-9_-]+)*$/.test(key)) {
    throw new Error(`${where}: unsupported key ${JSON.stringify(key)}`);
  }
  return key.split('.').map((part) => part.trim());
}

function parseValue(text, where) {
  const value = text.trim();
  if (!value) throw new Error(`${where}: missing value`);
  if (value[0] === '"' || value[0] === "'") return parseString(value, where);
  if (value[0] === '[') {
    if (value.at(-1) !== ']') throw new Error(`${where}: unterminated array`);
    const inner = value.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevel(inner, ',').map((part, index) => {
      if (!part.trim()) throw new Error(`${where}: empty array element ${index}`);
      return parseValue(part, where);
    });
  }
  if (value[0] === '{') {
    if (value.at(-1) !== '}') throw new Error(`${where}: unterminated inline table`);
    const inner = value.slice(1, -1).trim();
    const table = {};
    if (!inner) return table;
    for (const part of splitTopLevel(inner, ',')) {
      if (!part.trim()) throw new Error(`${where}: empty inline-table entry`);
      const eq = part.indexOf('=');
      if (eq < 0) throw new Error(`${where}: inline-table entry without '='`);
      const key = parseKeyName(part.slice(0, eq), where);
      setPath(table, key, parseValue(part.slice(eq + 1), where), where);
    }
    return table;
  }
  if (value === 'true') return true;
  if (value === 'false') return false;
  if (/^[+-]?\d[\d_]*$/.test(value)) return Number(value.replaceAll('_', ''));
  if (/^[+-]?\d[\d_]*\.\d[\d_]*([eE][+-]?\d+)?$/.test(value) || /^[+-]?\d[eE][+-]?\d+$/.test(value)) {
    return Number(value.replaceAll('_', ''));
  }
  // Bare date-times (e.g. generated = 2026-12-04T10:00:00Z) stay strings.
  if (/^\d{4}-\d{2}-\d{2}([T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})?)?$/.test(value)) {
    return value;
  }
  throw new Error(`${where}: unsupported value ${JSON.stringify(value)}`);
}

function setPath(target, path, value, where) {
  const keys = Array.isArray(path) ? path : [path];
  let cursor = target;
  for (let i = 0; i < keys.length - 1; i += 1) {
    const key = keys[i];
    if (cursor[key] === undefined) cursor[key] = {};
    if (cursor[key] === null || typeof cursor[key] !== 'object' || Array.isArray(cursor[key])) {
      throw new Error(`${where}: key ${keys.join('.')} conflicts with a scalar`);
    }
    cursor = cursor[key];
  }
  const last = keys[keys.length - 1];
  if (Object.hasOwn(cursor, last)) throw new Error(`${where}: duplicate key ${keys.join('.')}`);
  cursor[last] = value;
}

export function parseToml(text, source = 'toml') {
  const root = {};
  let table = root;
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const lineNo = i + 1;
    const where = `${source}:${lineNo}`;
    const line = stripComment(lines[i]).trim();
    if (!line) continue;
    if (line.startsWith('[[')) {
      throw new Error(`${where}: arrays of tables are not supported`);
    }
    if (line.startsWith('[')) {
      if (!line.endsWith(']')) throw new Error(`${where}: unterminated table header`);
      const name = line.slice(1, -1).trim();
      const path = parseKeyName(name, where);
      let cursor = root;
      for (const key of Array.isArray(path) ? path : [path]) {
        if (cursor[key] === undefined) cursor[key] = {};
        if (typeof cursor[key] !== 'object' || Array.isArray(cursor[key])) {
          throw new Error(`${where}: table ${name} conflicts with a scalar`);
        }
        cursor = cursor[key];
      }
      table = cursor;
      continue;
    }
    const eq = findEquals(line, where);
    const key = parseKeyName(line.slice(0, eq), where);
    let valueText = line.slice(eq + 1).trim();
    while (!valueIsComplete(valueText) && i + 1 < lines.length) {
      i += 1;
      valueText += `\n${stripComment(lines[i]).trim()}`;
    }
    if (!valueIsComplete(valueText)) throw new Error(`${where}: unterminated value`);
    setPath(table, key, parseValue(valueText, where), where);
  }
  return root;
}

function findEquals(line, where) {
  let quote = null;
  let depth = 0;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (quote) {
      if (quote === '"' && ch === '\\') i += 1;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '[' || ch === '{') depth += 1;
    else if (ch === ']' || ch === '}') depth -= 1;
    else if (ch === '=' && depth === 0) return i;
  }
  throw new Error(`${where}: expected key = value`);
}
