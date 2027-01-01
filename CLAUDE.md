# Orbstow

Windows app that shows Telegram accounts as drive letters. `crates/td-core` is the engine (no UI),
`src-tauri` the window and tray, `ui` the React front end, `share` the Cloudflare Worker and web page behind links.

## Commands

- Everything: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all`
- One suite: `cargo test -p td-core --test drive_behaviour`
- Real drive letters through rclone and WinFsp, no Telegram: `cargo test -p td-core --test explorer -- --ignored --test-threads=1`
- Real Telegram, in its own test channels: `cargo run --release -p td-core --example live_check -- <data folder with a sign-in>`
- The same with an existing drive of the user, in a test folder that is removed again: add `--my-service --on-drive <label>`, and `--links` for links
  only. Let it end on its own, otherwise its clean-up is skipped. Telegram limits new channels, so prefer this to many runs without it.
- A file of 4.6 GB in parts of the real size: `cargo test -p td-core --test large_files -- --ignored`
- UI: in `ui/`, `npm run build` (type-checks too)
- Service for links: in `share/`, `npm run check`, `npm test`, `npm run build` (packs it into `src-tauri/vendor/share.json.gz`).
  After a build, `npm run fit` opens the page in Chrome at many window sizes and finds controls that are outside the window or covered.
  For the sandbox: `node dev.mjs` runs the service with Telegram in memory, then connect `http://127.0.0.1:8799` with the key `test-key`
  under Settings, Sharing. App and service each have their own memory, so names and changes cross over, but not the content of files.
- Names for addresses: `npx wrangler deploy` in `share/names` with the token of Orbstow's own account. It is not part of the service of the users.
  `node dev.mjs` gives out names too, for a sandbox started with `ORBSTOW_NAMES=http://127.0.0.1:8798/{}`. `--name` tests one with `live_check`.
- Run the app: `npm --prefix ui run dev`, then
  `cargo run -p orbstow --no-default-features -- --sandbox --data-dir <empty folder>`.
  While the real app runs, the sandbox needs `WEBVIEW2_USER_DATA_FOLDER` if it gets browser arguments.
  The sandbox is the real engine with real drive letters, but Telegram is replaced by memory.
  `ORBSTOW_SANDBOX_DELAY=150` slows it down to the pace of a real connection.
- Installer: `./scripts/fetch-tools.ps1` and the build in `share/`, then `npx @tauri-apps/cli@2 build --config src-tauri/tauri.release.json`. Needs
  `TAURI_SIGNING_PRIVATE_KEY`; without that config there is no signing and rclone and WinFsp are missing.

## Rules

- Never start a development build without `--sandbox` or `--data-dir`: the default data folder holds the
  user's real sign-in and drives.
- Never commit session files, keys or drive data, and never print them.
- No sample or placeholder data in the app. Show numbers only when the engine measured them.
- Never create or mount a drive the user did not ask for.
- UI texts are short, plain sentences. Rust errors reach the user through `TdError::user_message`.
- `ui/src/knowns` is vendored from Knowns UI. Do not edit it; wrap its parts in `ui/src/components`.
- `ui/src/lib/types.ts` mirrors the Rust structs by hand, and `crates/td-core/src/sharing.rs` mirrors `share/src/types.ts`. Change both together.
- Check a UI change in the real window: narrow (380 px) and wide, dark and light, by mouse and by keyboard.

## Facts that are not obvious

- A channel message is deleted only by the garbage queue in `db.rs`, after no file refers to it. Snapshots
  carry that queue, otherwise deleted files return after a restore.
- rclone gets its remote from a config file, never from `RCLONE_CONFIG_*` variables: those add a hash to the
  cache folder's name, and files not handed over before a restart would be lost (`mount.rs`).
- rclone sees "a" and "A" as two files and deletes the target before a rename. The engine ignores case, so `webdav.rs` hides names in other case from rclone.
- Files that were unsaved at the last end are sent by an rclone without a drive letter first (`send_rest` in `mount.rs`), because of rclone issue 9876.
- Windows can hold back the start of `rclone.exe` for minutes, so a mount can be cancelled and nothing may wait for it.
- Transfer blocks are 512 KiB because grammers panics on 1 MiB answers (`telegram/transfer.rs`).
- Telegram limits a file to 2000 MiB, so parts are at most 1900 MiB.
- `reconcile` drops files whose channel vanished only after a second check. One failed check is often the network.
- In the page for links, a file gets exactly the window (`.stage` in `style.css`). Grid and flex tracks there need `minmax(0, 1fr)` or `min-height: 0`,
  otherwise a large film pushes its controls out of the window. `npm run fit` checks this, and CI runs it.
- `custom-protocol` is on by default and embeds `ui/dist`. Without it the window loads the Vite server.
- Channels carry `#td-` tags and backups say `telegram-drive`, the app's old name. Changing either breaks existing drives.
- The sharing service holds the list of links, not the PC. A link finds its file by content, so a new file with an old
  name never appears in an old link.
- Bots cannot be added to a channel by id. The service reads copies in the `#td-shared` channel; the message `#td-service`
  there tells other PCs of the user where the service is.
- `*\shell\Orbstow.Share` in the registry is written only by the installed app (`src-tauri/src/share.rs`), never by test copies.
- A link to a file outside the drives belongs to the PC in `Source.pc`. Only that PC sends it, from `sharing/local.rs`, and its
  pieces in the channel for copies carry `#td-piece` until the file is complete.
- Folder backup (`pc_folders.rs`) is one way and compares size and time, without a list of its own. The list in `pc-folders/` only
  says which files this PC sent: nothing else is ever moved or deleted in the backup.
- The service never stores a whole IP address (`visitors.ts`), and the page tells visitors what the sender sees.
- Sign-in codes come from the user's own bot. The set-up (`setup.rs`) is kept in the user's own service, locked with the service key, and has
  the Cloudflare token. Keys of encrypted drives are in it only if the user switched that on, because the bot's chat opens it.
- The `#td-service` note leads a plain sign-in to that set-up. PCs complete each other's set-up instead of replacing it.
- Name and colour of a drive are in its index (`DriveLook` in `devices.rs`), so all PCs show the same. Letters belong to one PC.
- PCs add drives of the account on their own, except for those in `left_out` (removed here, or not wanted before 1.0) and `#td-td-test-`.
- Telegram's waits are kept per kind of request (`Waits` in `telegram/account.rs`), and a request whose wait still runs is not sent.
- After a refusal by the service, work in the background rests (`sharing/rest.rs`). Every refusal of the service itself has a `Retry-After`.
  One without it comes from Cloudflare: the free requests of the day are used up until midnight UTC.
- A PC asks for the newest index before it changes a link made by another PC (`prepare_link`), because it may not know the file yet.
- Cloudflare cuts a TCP connection of a Worker that gets 256 KiB in one piece, so `share/src/telegram.ts` writes 32 KiB at a time.
- `workers.dev` counts as a Free website. Some networks (Jio in the evening) give each connection to it only about 0.1 MB/s, while several
  connections add up. So a slow link is not always a fault of the service: compare with a plain file from the same address first.
- Films that browsers cannot play are converted with Windows' own `MediaTranscoder` (`transcode.rs`). It is missing on Windows Server.
- The web page with all files (`/`, `share/src/files.ts`, `sharing/web.rs`) never writes the index. PCs send a mirror of it, folder by folder.
  A change on the page is an op on top of the mirror, and one PC carries it out with the engine's functions. Its id goes into `web_op` of the index.
  An op names the file the user saw (`Seen`: size, time, first message) and a deletion its time, so a PC never touches another file with that name.
- After the page is turned off, the service keeps only open ops (`closing`), until a PC reports them with `web/done`.
- Uploads on the page go from the service to the folder's channel by the bot. So the bot is an admin there that may post, as long as the page is on.
- PCs do not poll the service. Each holds two sleeping WebSockets (`sharing/live.rs`): `/api/live` of `Gate` and `/api/web/live` of `Files`.
  They carry only words such as `links` or `work`, and the PC then asks. So every change in the service that a PC must know needs a `#call` there,
  otherwise it is noticed only after an hour. Without a connection, and with a service older than 1.1, the PC asks at intervals.
- The bot and the page get nothing of encrypted drives but their name and colour.
- Names such as `anna.orbstow-share.workers.dev` belong to Orbstow's own Cloudflare account (not the PiCode one), which has only the
  Worker `names` (`share/names`) and one tiny Worker per name, because `workers.dev` has no wildcards. An account may have 100 Workers.
  A change of names runs in the Durable Object one at a time (`book.ts`). Its table `doors` lists Workers that may exist, so none is forgotten.
  They lead visitors to the user's service with a proof (`share/src/front.ts`, `sharing/names.rs`). PCs never go through a name:
  `Access.url` is the service itself, `public_url()` is what people see.
- All names count as one site for browsers, so cookies of the page need the prefix `__Host-`, and with it `Path=/`.
- The file `connected` in the data folder lists the drives to connect at the next start, besides those with `auto_mount`.
- A bot's access to a channel is kept per bot (`telegram.ts`). After a change of the bot the old keys give `CHANNEL_INVALID`.
- The public name must not contain "Telegram" (Telegram API terms 2.3), and sign-in must say the app is unofficial (2.2).

## Website

- `docs/` is the website (GitHub Pages from `main`). The app is also listed in the `picode-apps` repository.

## Git

- Commit, push or release only when asked. Then: branch from `main`, raise the version in `Cargo.toml`,
  `ui/package.json` and `share/package.json`, update `CHANGELOG.md`, run all checks, open a pull request. After the merge, pushing the tag `vX.Y.Z` publishes the release.
- No `Co-Authored-By` or "Generated with" lines.
