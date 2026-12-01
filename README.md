# Gathr

Gathr is an open-source desktop app for working with your own AI agents, from different providers (Claude Code, Codex and more), on your own computer: an assistant for everyday asks, your own specialists, and a team with a lead when the work is a project, talking in one chat where teammates check the lead's answer, with logging built in, so you can see how the agents work and make it better.

## Status

Early, with a working Windows/macOS desktop window and local browser UI. Claude Code and Codex accounts, diagnostics and updates are built. The chat and the way agents work as a team were started over on 2026-11-20: [`AGENTS.md`](AGENTS.md) says what was kept. Since then the new chat is built, one timeline with reactions, a board and questions to the person, and so are the assistant's own chat, scheduled work, terminals and a browser beside the chat, and `gathr connect` for AI apps outside Gathr. What is built is in [`docs/architecture.md`](docs/architecture.md). How Gathr was built before that day is in [`docs/archive/`](docs/archive/README.md), as history.

## Build and check

Needs [Rust](https://rustup.rs) (`rust-toolchain.toml` pins the version), Node 24 (`ui/.node-version`) and [cargo-nextest](https://nexte.st) (`cargo install cargo-nextest --locked`). Run `npm ci` in `ui/` first; repeat it when the lockfile changes.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nextest run --workspace --locked
bash scripts/check-file-size.sh
node scripts/scrub-frames.check.mjs
node scripts/registry.check.mjs
node scripts/docs.check.mjs
node scripts/release.check.mjs
```

In `ui/`:

```sh
npx biome ci
npx tsc --noEmit
npx vitest run
npx vite build
```

UI tests use Edge on Windows and WebKit on macOS (`npx playwright install webkit` once).
For an isolated seeded desktop check, run from the repo root:

```sh
cargo dev --port 47100 --data ./dev-data --seed --window
```

Use a test folder for `--data`; Ctrl+C stops the service and window.
CI runs the checks on Windows and macOS for every pull request and every push to `main`. [`docs/running.md`](docs/running.md) says how to run a service, and [`docs/building.md`](docs/building.md) how to check and diagnose one.

## Contributing

Read [`AGENTS.md`](AGENTS.md): it is the rulebook for people and agents alike.

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
