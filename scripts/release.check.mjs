// Exercise the real release commands against fixture build outputs, without running an installer.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, verify } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const dir = mkdtempSync(join(tmpdir(), 'gathr-release-check-'));
const windows = process.platform === 'win32';
const exe = windows ? '.exe' : '';
const triple = windows ? 'x86_64-pc-windows-msvc' : 'aarch64-apple-darwin';
const targetName = windows ? 'win32-x64' : 'darwin-arm64';
const version = '0.1.999';
const target = join(dir, 'target');
const fixture = join(dir, 'repo');
const out = join(dir, 'out');
const tar = windows ? join(process.env.SystemRoot, 'System32/tar.exe') : '/usr/bin/tar';
const cli = join(root, 'ui/node_modules/@tauri-apps/cli/tauri.js');
const modules = join(fixture, 'ui/node_modules');
const archive = `gathrd-${version}-${targetName}.tar.gz`;
function put(path, text) {
  mkdirSync(join(path, '..'), { recursive: true });
  writeFileSync(path, text);
}
const json = (path) => JSON.parse(readFileSync(path, 'utf8'));
const text = (b64) => Buffer.from(b64, 'base64').toString('utf8');
// minisign's check of a prehashed signature, as the service makes it: Ed25519 over the file's BLAKE2b-512.
function signedBy(file, signature, publicKey) {
  const key = Buffer.from(text(publicKey).split('\n')[1], 'base64');
  const sig = Buffer.from(text(signature).split('\n')[1], 'base64');
  assert.equal(sig.subarray(0, 2).toString(), 'ED', 'a prehashed signature');
  assert.ok(sig.subarray(2, 10).equals(key.subarray(2, 10)), 'signed by that key');
  const jwk = { kty: 'OKP', crv: 'Ed25519', x: key.subarray(10).toString('base64url') };
  const hash = createHash('blake2b512').update(readFileSync(file)).digest();
  return verify(null, hash, { key: jwk, format: 'jwk' }, sig.subarray(10));
}
try {
  mkdirSync(join(fixture, 'scripts'), { recursive: true });
  copyFileSync(join(root, 'scripts/release.mjs'), join(fixture, 'scripts/release.mjs'));
  for (const program of ['gathrd', 'gathr']) put(join(target, `release/${program}${exe}`), program);
  put(join(fixture, 'ui/dist/index.html'), '<p>Fixture UI</p>');
  const command = (env, ...args) => execFileSync(process.execPath, [join(fixture, 'scripts/release.mjs'), ...args], {
    env: { ...env, CARGO_TARGET_DIR: target }, stdio: 'pipe',
  });
  // A pull request's build never has the key.
  const keyless = { ...process.env };
  for (const name of ['TAURI_SIGNING_PRIVATE_KEY', 'TAURI_SIGNING_PRIVATE_KEY_PATH', 'TAURI_SIGNING_PRIVATE_KEY_PASSWORD']) delete keyless[name];
  command(keyless, 'sidecar');
  assert.equal(readFileSync(join(fixture, `crates/gathr-app/binaries/gathr-${triple}${exe}`), 'utf8'), 'gathr',
    'sidecar must stage the CLI for the installer');
  const bundle = join(target, 'release/bundle');
  const installer = windows ? `nsis/Gathr_${version}_x64-setup.exe` : `dmg/Gathr_${version}_aarch64.dmg`;
  put(join(bundle, installer), 'fixture installer');
  if (!windows) {
    for (const program of ['gathrd', 'gathr']) put(join(bundle, `macos/Gathr.app/Contents/MacOS/${program}`), `signed ${program}`);
  }

  // Unsigned, as a pull request builds: `tauri build` made no window update, and nothing is signed.
  const unsigned = join(dir, 'unsigned');
  command(keyless, 'collect', version, unsigned, 'unsigned');
  const part = json(join(unsigned, `${targetName}.json`));
  assert.equal(part.window, undefined, 'an unsigned build offers no window update');
  assert.equal(part.gathrd.signature, undefined, 'an unsigned build signs no service archive');
  command(keyless, 'feeds', version, unsigned, 'http://127.0.0.1:47199');
  assert.equal(json(join(unsigned, 'gathrd.json')).platforms[targetName].signature, undefined);
  assert.deepEqual(json(join(unsigned, 'latest.json')).platforms, {});
  assert.throws(() => command(keyless, 'collect', version, unsigned, 'signed'), 'collect takes only "unsigned"');

  const update = windows ? installer : 'macos/Gathr.app.tar.gz';
  if (!windows) put(join(bundle, update), 'fixture update');
  put(join(bundle, `${update}.sig`), 'fixture signature');
  if (existsSync(cli)) {
    // Signed, as main builds, with a key made here and gone with the folder: never a committed one.
    symlinkSync(join(root, 'ui/node_modules'), modules, 'junction');
    assert.throws(() => command(keyless, 'collect', version, join(dir, 'no-key')), 'collect without the key must fail');
    const keyFile = join(dir, 'throwaway.key');
    execFileSync(process.execPath, [cli, 'signer', 'generate', '--ci', '-p', '', '-w', keyFile], { stdio: 'pipe' });
    const env = { ...keyless, TAURI_SIGNING_PRIVATE_KEY: readFileSync(keyFile, 'utf8'), TAURI_SIGNING_PRIVATE_KEY_PASSWORD: '' };
    command(env, 'collect', version, out);
    command(env, 'feeds', version, out, 'https://example.invalid/releases');
    const signature = json(join(out, 'gathrd.json')).platforms[targetName].signature;
    assert.ok(signedBy(join(out, archive), signature, readFileSync(`${keyFile}.pub`, 'utf8')), 'the archive signature checks');
    assert.ok(!existsSync(join(out, `${archive}.sig`)), 'no .sig file is published');
    assert.equal(json(join(out, 'latest.json')).platforms[json(join(out, `${targetName}.json`)).window.target].signature,
      'fixture signature');
    const unpacked = join(dir, 'unpacked');
    mkdirSync(unpacked);
    execFileSync(tar, ['-xzf', join(out, archive), '-C', unpacked]);
    assert.equal(readFileSync(join(unpacked, `gathr${exe}`), 'utf8'), windows ? 'gathr' : 'signed gathr',
      'service updates must carry the same CLI bytes as the app');
    assert.equal(readFileSync(join(unpacked, 'ui/index.html'), 'utf8'), '<p>Fixture UI</p>');
  } else {
    console.log(`Signed release not checked: ${cli} isn't installed (npm ci in ui)`);
  }
  const config = json(join(root, 'crates/gathr-app/tauri.release.conf.json'));
  assert.ok(config.bundle.externalBin.includes('binaries/gathr'), 'Tauri must package the CLI');
  assert.equal(config.bundle.resources['../../designs/notices/'], 'notices/', 'the installer must carry the notices');
  console.log('Release CLI staging and update archive passed');
} finally {
  // The link first, so nothing under the real ui/node_modules is ever removed.
  if (existsSync(modules)) unlinkSync(modules);
  rmSync(dir, { recursive: true, force: true });
}
