# Contributing to Orbstow

Thanks for helping! Bug reports, documentation fixes and pull requests are all welcome.

## Reporting a bug

Open a [bug report](https://github.com/saivaibhavv/Orbstow/issues/new/choose). The log is in the `logs` folder of the
data folder shown under **Settings → About**. **Never attach other files from that folder**, they contain your sign-in.

## Development setup

You need Windows 10 or 11, [Rust](https://rustup.rs) with the MSVC build tools, Node.js 22 or newer, and
[WinFsp](https://winfsp.dev) and [rclone](https://rclone.org) for real drive letters.

```powershell
git clone https://github.com/saivaibhavv/Orbstow.git
cd Orbstow
npm --prefix ui ci
npm --prefix ui run dev

# In a second terminal. Real engine and real drive letters, but no Telegram.
cargo run -p orbstow --no-default-features -- --sandbox --data-dir "$env:TEMP\orbstow-dev"
```

Always use `--sandbox` or `--data-dir` for development, so that it never touches your installed copy.

| Task | Command |
| --- | --- |
| Tests | `cargo test --workspace` |
| Tests with real drive letters | `cargo test -p td-core --test explorer -- --ignored --test-threads=1` |
| Check against real Telegram | `cargo run --release -p td-core --example live_check -- <data folder>` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all --check` |
| User interface | `npm --prefix ui run build` |
| Service for links | in `share/`: `npm ci`, then `npm run check`, `npm test` and `npm run build` (packs it for the app) |
| Installer | `./scripts/fetch-tools.ps1`, then `npx @tauri-apps/cli@2 build` with `--config src-tauri/tauri.release.json` |

`crates/td-core` is the engine, `src-tauri` the window and the tray icon, `ui` the interface,
`share` the Cloudflare Worker behind links. If you publish your own
version, please use [your own Telegram API ID](https://core.telegram.org/api/obtaining_api_id) and your own update key.

## Pull requests

1. Fork and create a branch from `main` (`feature/…` or `fix/…`).
2. Keep changes focused and add or update tests.
3. Make sure tests, clippy and the UI build pass. CI checks them too.
4. Add a line under **Unreleased** in [CHANGELOG.md](CHANGELOG.md).

## Releasing (maintainers)

1. Raise the version in `Cargo.toml`, `ui/package.json` and `share/package.json` and complete `CHANGELOG.md`, in a pull request.
2. After the merge: `git tag v1.0.0 && git push origin v1.0.0`.
3. The **Release** workflow builds, signs and publishes everything. It needs the repository secret
   `TAURI_SIGNING_PRIVATE_KEY`. Without that key no installed copy accepts an update, so keep a backup of it.

By contributing you agree that your contributions are licensed under the [MIT License](LICENSE).
Please follow our [Code of Conduct](CODE_OF_CONDUCT.md).
