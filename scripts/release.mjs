// Gathr's release files, the same in CI (.github/workflows/release.yml) and in a local check.
//
//   node scripts/release.mjs stamp <version>       the workspace's version, in Cargo.toml and Cargo.lock
//   node scripts/release.mjs sidecar               target/release/{gathrd,gathr} beside the window, for `tauri build`
//   node scripts/release.mjs collect <version> <out> [unsigned]
//       after `tauri build`: this system's installer, its update and signature, and gathrd/gathr with the built
//       UI as gathrd-<version>-<target>.tar.gz (0031), signed with the updater's key (TAURI_SIGNING_PRIVATE_KEY and
//       its _PASSWORD, through the Tauri CLI), into <out>, with <out>/<target>.json naming them. `unsigned`, for
//       a pull request's build, which never gets the key: no window update and no signatures.
//   node scripts/release.mjs feeds <version> <dir> <base url>
//       every <target>.json in <dir> into gathrd.json (the service's feed) and latest.json (the window's)
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, cpSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = join(import.meta.dirname, "..");
const target = process.env.CARGO_TARGET_DIR ?? join(root, "target");
const windows = process.platform === "win32";
const exe = windows ? ".exe" : "";
// Cass's targets (platform::release_target) and the updater's, for the systems Gathr ships on.
const systems = {
  win32: { target: "win32-x64", updater: "windows-x86_64", triple: "x86_64-pc-windows-msvc" },
  darwin: { target: "darwin-arm64", updater: "darwin-aarch64", triple: "aarch64-apple-darwin" },
};
const system = systems[process.platform];

function stamp(version) {
  if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) fail(`version ${version} isn't x.y.z`);
  const edit = (file, pattern, by) => {
    const path = join(root, file);
    const text = readFileSync(path, "utf8");
    const next = text.replace(pattern, by);
    if (next === text) fail(`${file}: nothing to stamp`);
    writeFileSync(path, next);
  };
  edit("Cargo.toml", /(\[workspace\.package\]\r?\nversion = )"[^"]*"/, `$1"${version}"`);
  edit("Cargo.lock", /(name = "gathr(?:-app)?"\r?\nversion = )"[^"]*"/g, `$1"${version}"`);
}

function sidecar() {
  const folder = join(root, "crates/gathr-app/binaries");
  mkdirSync(folder, { recursive: true });
  for (const program of ["gathrd", "gathr"]) {
    copyFileSync(join(target, `release/${program}${exe}`), join(folder, `${program}-${system.triple}${exe}`));
  }
}

function collect(version, out, mode) {
  if (mode !== undefined && mode !== "unsigned") fail(`collect: ${mode} isn't "unsigned"`);
  const signed = mode === undefined;
  mkdirSync(out, { recursive: true });
  const bundle = join(target, "release/bundle");
  const [installer, update] = windows
    ? [`nsis/Gathr_${version}_x64-setup.exe`, `nsis/Gathr_${version}_x64-setup.exe`]
    : [`dmg/Gathr_${version}_aarch64.dmg`, "macos/Gathr.app.tar.gz"];
  const updateName = windows ? `Gathr_${version}_x64-setup.exe` : `Gathr_${version}_aarch64.app.tar.gz`;
  copyFileSync(join(bundle, installer), join(out, installer.split("/")[1]));
  // A window update is only ever signed: unsigned, `tauri build` makes none (createUpdaterArtifacts off).
  const window = signed
    ? { target: system.updater, file: updateName, signature: readFileSync(join(bundle, `${update}.sig`), "utf8").trim() }
    : undefined;
  if (signed) copyFileSync(join(bundle, update), join(out, updateName));

  // gathrd, gathr and the built UI, as the service unpacks them: all at the archive's top. The same bytes the
  // installer puts in: on macOS the bundler signs gathrd again, and a copy that differs from the installed one
  // reads to the service as a rebuild, which it copies in again and so ends a trial with no rollback.
  const staging = join(out, `.gathrd-${system.target}`);
  rmSync(staging, { recursive: true, force: true });
  mkdirSync(staging);
  for (const program of ["gathrd", "gathr"]) {
    const source = windows ? join(target, `release/${program}.exe`) : join(bundle, `macos/Gathr.app/Contents/MacOS/${program}`);
    copyFileSync(source, join(staging, `${program}${exe}`));
  }
  cpSync(join(root, "ui/dist"), join(staging, "ui"), { recursive: true });
  const archive = `gathrd-${version}-${system.target}.tar.gz`;
  execFileSync(tar(), ["-czf", join(out, archive), "-C", staging, `gathrd${exe}`, `gathr${exe}`, "ui"], { stdio: "inherit" });
  rmSync(staging, { recursive: true });

  const gathrd = { target: system.target, file: archive, ...hashed(join(out, archive)) };
  if (signed) gathrd.signature = sign(join(out, archive), version);
  writeFileSync(join(out, `${system.target}.json`), `${JSON.stringify({ gathrd, window }, null, 2)}\n`);
}

// The Tauri CLI's signer, as `tauri build` signs the window's update: the same key, from the environment.
// Without a key it fails, and so the release does.
function sign(file, version) {
  const cli = join(root, "ui/node_modules/@tauri-apps/cli/tauri.js");
  execFileSync(process.execPath, [cli, "signer", "sign", "--app-version", version, file], { stdio: ["ignore", "ignore", "inherit"] });
  const signature = readFileSync(`${file}.sig`, "utf8").trim();
  rmSync(`${file}.sig`);
  return signature;
}

function feeds(version, dir, base) {
  const parts = readdirSync(dir)
    .filter((f) => Object.values(systems).some((s) => f === `${s.target}.json`))
    .map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")));
  if (parts.length === 0) fail(`${dir} has no <target>.json`);
  const gathrd = { version, platforms: {} };
  const latest = { version, pub_date: new Date().toISOString(), platforms: {} };
  for (const { gathrd: g, window: w } of parts) {
    gathrd.platforms[g.target] = { file: g.file, sha256: g.sha256, size: g.size, signature: g.signature };
    if (w) latest.platforms[w.target] = { signature: w.signature, url: `${base.replace(/\/$/, "")}/${w.file}` };
  }
  writeFileSync(join(dir, "gathrd.json"), `${JSON.stringify(gathrd, null, 2)}\n`);
  writeFileSync(join(dir, "latest.json"), `${JSON.stringify(latest, null, 2)}\n`);
}

function hashed(file) {
  return { sha256: createHash("sha256").update(readFileSync(file)).digest("hex"), size: statSync(file).size };
}

// The system's own tar (bsdtar on both), by its full path, as the service unpacks with.
function tar() {
  return windows ? join(process.env.SystemRoot ?? "C:\\Windows", "System32\\tar.exe") : "/usr/bin/tar";
}

function fail(why) {
  console.error(`release: ${why}`);
  process.exit(1);
}

const [command, ...args] = process.argv.slice(2);
if (!system && ["sidecar", "collect"].includes(command)) fail(`${process.platform} ships no release`);
const commands = { stamp, sidecar, collect, feeds };
if (!commands[command]) fail("usage: stamp <version> | sidecar | collect <version> <out> [unsigned] | feeds <version> <dir> <base url>");
commands[command](...args);
