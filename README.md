# TelegramDrive

A native Windows desktop app built in **Rust + Tauri v2** that mounts your Telegram account(s) as real virtual drive letters in Windows Explorer.

## Features

- **Multiple drives & accounts** — Mount multiple independent drive letters (`D:`–`Z:` or any free custom letter; Windows-occupied letters are automatically blocked). Add multiple Telegram accounts and choose whether to **segregate them per drive** or **pool them together**.
- **Folders as private channels** — Every root folder you create maps to a private Telegram channel. Renaming a folder renames the channel; deleting a folder safely detaches it while keeping the Telegram channel and files intact.
- **Large file splitting & streaming** — Oversized files split automatically into sequential Telegram chunks on upload and compile seamlessly on read (with HTTP `Range` support for media seeking).
- **Optional AES-256-GCM encryption** — Encrypt file chunks locally before uploading.
- **Drive health & upload queue** — Monitor uptime, DC latency, chunk progress, and resolve sync conflicts across every drive from one view.
- **Media library** — Browse uploaded files grouped into Photos, Videos, Music, Documents, Archives, and Programs.
- **First-run walkthrough & login** — Guided setup tour with **QR code scan** and **Phone number + 5-digit OTP** (+ optional 2FA password) login flows.
- **Visual effects control** — Choose **Full**, **Minimal** (default), or **None** in **Settings → Appearance**.

## Development

```powershell
# Run Rust core unit & WebDAV integration tests
cargo test -p td-core

# Build frontend UI
cd ui; npm install; npm run build

# Run desktop app in isolated sandbox mode
cargo run -p telegram-drive -- --sandbox --data-dir .\.sandbox-data

# Build Windows release executable
cargo build --release -p telegram-drive
```

## Requirements for Live Mounting

- Install [WinFsp](https://winfsp.dev/) and ensure `rclone.exe` is available on `PATH` (or in `vendor/rclone.exe`) for unlimited file sizes above 50 MB. Without WinFsp, the app falls back to native Windows WebDAV (50 MB per-file limit).
- Provide your Telegram `api_id` and `api_hash` in **Settings → Telegram** for live account connections.

## License

MIT
