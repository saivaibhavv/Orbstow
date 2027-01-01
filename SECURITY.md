# Security Policy

## Supported versions

Security fixes are made for the latest release. Please update before reporting.

## Reporting a vulnerability

**Please don't open a public issue for security problems.** Report privately through GitHub:
[**Security → Report a vulnerability**](https://github.com/saivaibhavv/Orbstow/security/advisories/new).

Include what you found, how to reproduce it and the impact you think it has.

## What protects what

- **Sign-in.** The Telegram session is encrypted with Windows data protection (DPAPI) for your Windows user. Never
  attach files from the data folder to an issue: they give access to your Telegram account.
- **Files.** Channels are private. Telegram stores files on its servers and can technically read them, unless the
  drive is encrypted. Encrypted drives use AES-256-GCM on your PC; only you know the passphrase.
- **Local server.** The drive is served to rclone on `127.0.0.1` with a new random token at every start.
- **Updates** are only installed when they are signed with the project's key. Releases are built by GitHub Actions
  from this repository; compare downloads with `SHA256SUMS.txt`.
- **Links.** They run on your own Cloudflare account. The service there knows a bot that can read only the channel with
  shared files, never your sign-in. Passwords of links are stored as salted hashes. Keep your Cloudflare token private.
- **Signing in another PC.** The set-up travels through your own service, locked with a key made from the code on
  screen. A code lets in one PC and is valid for ten minutes.
- **Network.** The app talks to Telegram, to GitHub to look for updates, and to your sharing service if you have one.
  There is no telemetry.
