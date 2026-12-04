// node --test suite for the module-repository tooling. No network.
//
// Run: node --test tools/repo/test.mjs

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { after, test } from 'node:test';

const ROOT = fileURLToPath(new URL('../..', import.meta.url));
const TOOLS = join(ROOT, 'tools', 'repo');
const KEY_ID = 'test-key-2026';

const WORK = mkdtempSync(join(tmpdir(), 'charlotte-repo-test-'));
after(() => rmSync(WORK, { recursive: true, force: true }));

function run(script, args, options = {}) {
  const result = spawnSync(process.execPath, [join(TOOLS, script), ...args], {
    encoding: 'utf8',
    cwd: ROOT,
    ...options,
  });
  assert.equal(result.signal, null, `${script} did not exit cleanly`);
  return result;
}

function caseDir(name) {
  const dir = join(WORK, name.replace(/[^a-z0-9-]+/gi, '-'));
  mkdirSync(dir, { recursive: true });
  return dir;
}

function isoFromNow(offsetMs) {
  return new Date(Date.now() + offsetMs).toISOString();
}

function baseIndex(overrides = {}) {
  const index = {
    schema_version: 1,
    repo: { id: 'test-repo', url: 'https://modules.example.test' },
    sequence: 2,
    generated: isoFromNow(-60000),
    expires: isoFromNow(7 * 86400000),
    core: { min: '0.1.0', abi: [1] },
    keys: [],
    signatures: [],
    modules: [
      {
        id: 'demo-module',
        name: 'Demo Module',
        version: '0.1.0',
        abi: 1,
        os: ['linux'],
        arch: ['x86_64'],
        license: 'MIT',
        provenance: { cleanroom: true },
        assets: [
          {
            os: 'linux',
            arch: 'x86_64',
            url: 'https://modules.example.test/demo-module/0.1.0/demo-module-0.1.0-linux-x86_64.tar.zst',
            size: 5,
            sha256: 'a'.repeat(64),
            signature: '',
          },
        ],
      },
    ],
    ...overrides,
  };
  return index;
}

function writeIndex(dir, index) {
  const path = join(dir, 'index.json');
  writeFileSync(path, `${JSON.stringify(index, null, 2)}\n`);
  return path;
}

function keygen(dir) {
  const pem = join(dir, 'private.pem');
  const result = run('keygen.mjs', ['--out', pem]);
  assert.equal(result.status, 0, result.stderr);
  const publicKey = result.stdout.trim();
  assert.equal(Buffer.from(publicKey, 'base64').length, 32, 'public key must be 32 raw bytes');
  return { pem, publicKey };
}

function signIndex(indexPath, pem, extra = []) {
  const result = run('sign-index.mjs', ['--index', indexPath, '--key', pem, '--key-id', KEY_ID, ...extra]);
  assert.equal(result.status, 0, result.stderr);
  assert.ok(existsSync(`${indexPath}.sig`));
}

function verify(indexPath, publicKey, extra = []) {
  return run('verify-index.mjs', ['--index', indexPath, '--key', `${KEY_ID}=${publicKey}`, ...extra]);
}

function signedIndexFixture(dir, indexOverrides = {}, extraSign = []) {
  const { pem, publicKey } = keygen(dir);
  const index = baseIndex(indexOverrides);
  index.keys = [{ id: KEY_ID, algorithm: 'ed25519', public_key: publicKey }];
  const indexPath = writeIndex(dir, index);
  signIndex(indexPath, pem, extraSign);
  return { pem, publicKey, indexPath, index };
}

test('keygen writes a PKCS#8 key and refuses to overwrite it', () => {
  const dir = caseDir('keygen');
  const { pem, publicKey } = keygen(dir);
  assert.match(readFileSync(pem, 'utf8'), /^-----BEGIN PRIVATE KEY-----/);
  assert.equal(Buffer.from(publicKey, 'base64').length, 32);

  const again = run('keygen.mjs', ['--out', pem]);
  assert.notEqual(again.status, 0, 'second keygen must fail');
  assert.match(again.stderr, /refusing to overwrite/);

  const missingOut = run('keygen.mjs', []);
  assert.equal(missingOut.status, 2, 'usage errors exit 2');
});

test('sign-index then verify-index succeeds over exact bytes', () => {
  const dir = caseDir('roundtrip');
  const { publicKey, indexPath } = signedIndexFixture(dir);
  const result = verify(indexPath, publicKey);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^ok /);
  assert.equal(result.stderr, '');
});

test('tampering one byte of index.json fails verification', () => {
  const dir = caseDir('tamper');
  const { publicKey, indexPath } = signedIndexFixture(dir);
  const original = readFileSync(indexPath, 'utf8');
  writeFileSync(indexPath, original.replace('"Demo Module"', '"Demo Modul3"'));
  assert.notEqual(original, readFileSync(indexPath, 'utf8'));

  const result = verify(indexPath, publicKey);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /bad signature/);
});

test('an unpinned key id fails even with a valid signature', () => {
  const dir = caseDir('wrong-key-id');
  const { indexPath } = signedIndexFixture(dir);
  const other = keygen(caseDir('wrong-key-id-other'));

  const result = run('verify-index.mjs', ['--index', indexPath, '--key', `other-key-2026=${other.publicKey}`]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /no valid signature from pinned key other-key-2026/);
});

test('expired index fails unless --allow-expired, which warns', () => {
  const dir = caseDir('expired');
  const { publicKey, indexPath } = signedIndexFixture(dir, { expires: isoFromNow(-86400000) });

  const strict = verify(indexPath, publicKey);
  assert.equal(strict.status, 1);
  assert.match(strict.stderr, /index expired/);

  const allowed = verify(indexPath, publicKey, ['--allow-expired']);
  assert.equal(allowed.status, 0, allowed.stderr);
  assert.match(allowed.stderr, /warning: index expired/);
});

test('sequence rollback fails against --min-sequence', () => {
  const dir = caseDir('sequence');
  const { publicKey, indexPath } = signedIndexFixture(dir, { sequence: 2 });

  const ok = verify(indexPath, publicKey, ['--min-sequence', '2']);
  assert.equal(ok.status, 0, ok.stderr);

  const rollback = verify(indexPath, publicKey, ['--min-sequence', '10']);
  assert.equal(rollback.status, 1);
  assert.match(rollback.stderr, /rollback/);
});

test('asset hash and size mismatch fails, matching values pass', () => {
  const dir = caseDir('asset');
  const { publicKey, indexPath } = signedIndexFixture(dir);
  const assetPath = join(dir, 'demo-module-0.1.0-linux-x86_64.tar.zst');
  const bytes = Buffer.from('fake tarball bytes');
  writeFileSync(assetPath, bytes);
  const digest = createHash('sha256').update(bytes).digest('hex');

  const mismatch = verify(indexPath, publicKey, ['--asset', assetPath, '--sha256', 'b'.repeat(64)]);
  assert.equal(mismatch.status, 1);
  assert.match(mismatch.stderr, /sha256 .* != expected/);

  const wrongSize = verify(indexPath, publicKey, ['--asset', assetPath, '--sha256', digest, '--size', '999']);
  assert.equal(wrongSize.status, 1);
  assert.match(wrongSize.stderr, /size .* != expected/);

  const good = verify(indexPath, publicKey, [
    '--asset', assetPath, '--sha256', digest, '--size', String(bytes.length),
  ]);
  assert.equal(good.status, 0, good.stderr);
});

test('verify-index usage errors exit 2', () => {
  const dir = caseDir('usage');
  const indexPath = writeIndex(dir, baseIndex());
  const noKey = run('verify-index.mjs', ['--index', indexPath]);
  assert.equal(noKey.status, 2);
  assert.match(noKey.stderr, /at least one --key/);

  const badKey = run('verify-index.mjs', ['--index', indexPath, '--key', 'not-a-pair']);
  assert.equal(badKey.status, 2);
});

test('build-index emits a schema-shaped index and copies provenance', () => {
  const dir = caseDir('build');
  const modulesDir = join(dir, 'modules');
  const assetDir = join(dir, 'assets');
  mkdirSync(join(modulesDir, 'with-prov'), { recursive: true });
  mkdirSync(join(modulesDir, 'no-prov'), { recursive: true });
  mkdirSync(assetDir, { recursive: true });

  writeFileSync(join(modulesDir, 'with-prov', 'module.toml'), `id = "with-prov"
name = "With Provenance"
version = "1.2.3"
abi = 1
os = ["linux"]
arch = ["x86_64"]
license = "MIT"
summary = "Has a provenance table."

[provenance]
cleanroom = true
vendored = false
sources = ["HID++ 2.0 notes"]
`);

  writeFileSync(join(modulesDir, 'no-prov', 'module.toml'), `id = "no-prov"
name = "No Provenance"
version = "0.1.0"
abi = 1
os = ["linux"]
arch = ["x86_64"]
license = "MIT"
`);

  const withProvAsset = join(assetDir, 'with-prov-1.2.3-linux-x86_64.tar.zst');
  const noProvAsset = join(assetDir, 'no-prov-0.1.0-linux-x86_64.tar.zst');
  writeFileSync(withProvAsset, 'with provenance tarball');
  writeFileSync(noProvAsset, 'no provenance tarball');

  const outPath = join(dir, 'index.json');
  const result = run('build-index.mjs', [
    '--modules-dir', modulesDir,
    '--asset-dir', assetDir,
    '--out', outPath,
    '--sequence', '5',
  ]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /no-prov.*no provenance table/);

  const index = JSON.parse(readFileSync(outPath, 'utf8'));
  assert.equal(index.sequence, 5);
  assert.deepEqual(index.keys, []);
  assert.deepEqual(index.signatures, []);

  // Required fields straight from the published schema, not from this tool.
  const schema = JSON.parse(readFileSync(join(ROOT, 'docs', 'module-repo.schema.json'), 'utf8'));
  for (const field of schema.required) {
    assert.ok(field in index, `index missing schema-required field ${field}`);
  }
  const moduleRequired = schema.$defs.module.required;
  const assetRequired = schema.$defs.module.properties.assets.items.required;
  assert.equal(index.modules.length, 2);
  for (const module of index.modules) {
    for (const field of moduleRequired) {
      assert.ok(field in module, `${module.id} missing schema-required field ${field}`);
    }
    assert.ok(module.assets.length >= 1, `${module.id} has no assets`);
    for (const asset of module.assets) {
      for (const field of assetRequired) {
        assert.ok(field in asset, `${module.id} asset missing required field ${field}`);
      }
      assert.match(asset.sha256, /^[a-f0-9]{64}$/);
      assert.ok(asset.size >= 1 && asset.size <= 134217728);
    }
  }

  const built = index.modules.find((m) => m.id === 'with-prov');
  assert.deepEqual(built.provenance, {
    cleanroom: true,
    vendored: false,
    sources: ['HID++ 2.0 notes'],
  });
  const plain = index.modules.find((m) => m.id === 'no-prov');
  assert.deepEqual(plain.provenance, { cleanroom: true });

  const asset = built.assets[0];
  assert.equal(asset.size, Buffer.byteLength('with provenance tarball'));
  assert.equal(
    asset.sha256,
    createHash('sha256').update('with provenance tarball').digest('hex'),
  );
  assert.equal(
    asset.url,
    'https://modules.charlotte.dev/with-prov/1.2.3/with-prov-1.2.3-linux-x86_64.tar.zst',
  );

  // The built index has no keys yet, so it cannot verify until signing keys are added.
  assert.equal(index.keys.length, 0);
});

test('build-index fails loudly on a manifest without required fields', () => {
  const dir = caseDir('build-missing');
  const modulesDir = join(dir, 'modules');
  const assetDir = join(dir, 'assets');
  mkdirSync(join(modulesDir, 'broken'), { recursive: true });
  mkdirSync(assetDir, { recursive: true });
  writeFileSync(join(modulesDir, 'broken', 'module.toml'), `id = "broken"
name = "Broken"
version = "0.1.0"
`);
  writeFileSync(join(assetDir, 'broken-0.1.0-linux-x86_64.tar.zst'), 'x');

  const result = run('build-index.mjs', [
    '--modules-dir', modulesDir,
    '--asset-dir', assetDir,
    '--out', join(dir, 'index.json'),
  ]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /missing required field abi/);
});

test('build-index omits modules without a matching tarball and warns', () => {
  const dir = caseDir('build-no-asset');
  const modulesDir = join(dir, 'modules');
  const assetDir = join(dir, 'assets');
  mkdirSync(join(modulesDir, 'orphan'), { recursive: true });
  mkdirSync(assetDir, { recursive: true });
  writeFileSync(join(modulesDir, 'orphan', 'module.toml'), `id = "orphan"
name = "Orphan"
version = "0.1.0"
abi = 1
license = "MIT"
os = ["linux"]
arch = ["x86_64"]

[provenance]
cleanroom = true
`);

  const outPath = join(dir, 'index.json');
  const result = run('build-index.mjs', [
    '--modules-dir', modulesDir,
    '--asset-dir', assetDir,
    '--out', outPath,
  ]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /no matching tarball/);
  const index = JSON.parse(readFileSync(outPath, 'utf8'));
  assert.deepEqual(index.modules, []);
  assert.deepEqual(index.core.abi, [1]);
});
