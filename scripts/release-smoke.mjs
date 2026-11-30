// CI only: installing NSIS touches the runner's app registration. Never install over a person's app.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

assert.equal(process.env.GITHUB_ACTIONS, 'true', 'Installer smoke runs only on disposable GitHub runners');
assert.ok(process.env.RUNNER_TEMP, 'RUNNER_TEMP is required');
const [version, output] = process.argv.slice(2);
assert.match(version, /^\d+\.\d+\.\d+$/);
assert.ok(output, 'release output folder is required');
const dir = mkdtempSync(join(process.env.RUNNER_TEMP, 'gathr-release-smoke-'));
const windows = process.platform === 'win32';
const exe = windows ? '.exe' : '';
const target = process.env.CARGO_TARGET_DIR ?? join(import.meta.dirname, '../target');
const installed = windows ? join(dir, 'installed') : join(target, 'release/bundle/macos/Gathr.app/Contents/MacOS');
const report = [];
const run = (program, args) => execFileSync(program, args, { encoding: 'utf8', timeout: 120_000, windowsHide: true });
function check(folder, label) {
  for (const name of ['gathr', 'gathrd']) {
    // Both Clap commands report their crate name, `gathr`, including the service executable.
    assert.equal(run(join(folder, name + exe), ['--version']).trim(), `gathr ${version}`, `${label}: ${name} version`);
  }
  const data = join(dir, label + '-data');
  run(join(folder, 'gathr' + exe), ['seed', '--data', data]);
  const health = JSON.parse(run(join(folder, 'gathr' + exe), ['diag', 'health', '--data', data]));
  assert.equal(health.database.opened, true, `${label}: seeded database opens`);
  assert.equal(resolve(health.database.path), resolve(join(data, 'gathr.db')), `${label}: explicit test data used`);
  report.push({ location: label, version, database_opened: health.database.opened, explicit_test_data: true });
  return data;
}
// The packaged gathrd serving on the test data and a free port: its /health says ok and it serves its UI's first
// page, found as an installed service finds it (beside it, or in a macOS bundle's Resources). Stopped by its pid.
async function serve(folder, label, data) {
  const ui = [join(folder, 'ui'), join(folder, '../Resources/ui')].find((p) => existsSync(p));
  assert.ok(ui, `${label}: no built UI beside gathrd`);
  const service = spawn(join(folder, 'gathrd' + exe), ['--data', data, '--port', '0', '--ui', ui], { stdio: 'ignore', windowsHide: true });
  const exited = new Promise((done) => service.once('exit', done));
  try {
    let info;
    for (let tries = 0; !info; tries++) {
      assert.ok(tries < 600, `${label}: gathrd wrote no service.json within 60 s`);
      assert.equal(service.exitCode, null, `${label}: gathrd exited`);
      await sleep(100);
      try {
        const read = JSON.parse(readFileSync(join(data, 'service.json'), 'utf8'));
        if (read.pid === service.pid) info = read;
      } catch {}
    }
    const base = `http://127.0.0.1:${info.port}`;
    const health = await (await fetch(`${base}/health`, { headers: { Authorization: `Bearer ${info.token}` } })).json();
    assert.equal(health.status, 'ok', `${label}: /health`);
    const page = await fetch(`${base}/`);
    assert.equal(page.status, 200, `${label}: the UI's first page`);
    assert.match(await page.text(), /<div id="root">/, `${label}: the UI's first page`);
  } finally {
    service.kill('SIGKILL');
    await exited;
  }
}
try {
  if (windows) run(resolve(output, `Gathr_${version}_x64-setup.exe`), ['/S', `/D=${installed}`]);
  const where = windows ? 'nsis-install' : 'mac-app';
  await serve(installed, where, check(installed, where));
  const unpacked = join(dir, 'service-update');
  mkdirSync(unpacked);
  const platform = windows ? 'win32-x64' : 'darwin-arm64';
  const tar = windows ? join(process.env.SystemRoot, 'System32/tar.exe') : '/usr/bin/tar';
  run(tar, ['-xzf', resolve(output, `gathrd-${version}-${platform}.tar.gz`), '-C', unpacked]);
  await serve(unpacked, 'service-update', check(unpacked, 'service-update'));
  writeFileSync(join(output, `diag-smoke-${platform}.json`), JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report));
} finally {
  // The runner is disposable: do not start the window, engines or an uninstaller's copied process; the service
  // started above is stopped by then.
  // Windows can hold a just-installed file for a moment (EPERM): retried, or a release whose checks
  // passed fails on its own clean-up.
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
}
