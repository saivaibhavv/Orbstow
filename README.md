<div align="center">

<img src="src-tauri/icons/icon.png" width="96" alt="Orbstow icon">

# Orbstow

**Your Telegram account as a drive in Windows Explorer. Free and open source.**

[![Latest release](https://img.shields.io/github/v/release/saivaibhavv/Orbstow?label=download&color=2563eb)](https://github.com/saivaibhavv/Orbstow/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/saivaibhavv/Orbstow/total?color=34c759)](https://github.com/saivaibhavv/Orbstow/releases)
[![CI](https://github.com/saivaibhavv/Orbstow/actions/workflows/ci.yml/badge.svg)](https://github.com/saivaibhavv/Orbstow/actions/workflows/ci.yml)
[![Windows 10 | 11 · x64 | ARM64](https://img.shields.io/badge/Windows%2010%20%7C%2011-x64%20%7C%20ARM64-0078d4?logo=windows)](#download)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/app-light.png">
  <img src="docs/assets/app-dark.png" width="760" alt="Orbstow: a connected drive with its speed, files and response time">
</picture>

</div>

Orbstow gives your Telegram account a drive letter. Save, open and move files with any program; they are kept in
private channels that only you can see, on your own account. There is no Orbstow server and no Orbstow account.

> Orbstow is an independent, unofficial app that uses the Telegram API. It is not made or endorsed by Telegram.

## Download

| Your PC | Installer (recommended) | Portable (no install) |
|---|---|---|
| **Windows x64** (Intel / AMD) | [Installer](https://github.com/saivaibhavv/Orbstow/releases/latest/download/Orbstow-x64-setup.exe) | [Portable](https://github.com/saivaibhavv/Orbstow/releases/latest/download/Orbstow-x64-portable.zip) |
| **Windows on ARM** (Snapdragon / Copilot+ PCs) | [Installer](https://github.com/saivaibhavv/Orbstow/releases/latest/download/Orbstow-arm64-setup.exe) | [Portable](https://github.com/saivaibhavv/Orbstow/releases/latest/download/Orbstow-arm64-portable.zip) |

Not sure which one you need? Open **Settings → System → About** and look at *System type*.
Checksums are in `SHA256SUMS.txt` on each release.

> **"Windows protected your PC"?** The app isn't code-signed yet, so SmartScreen may warn about a new download.
> Click **More info → Run anyway**. Every release is built from this source code by
> [GitHub Actions](https://github.com/saivaibhavv/Orbstow/actions/workflows/release.yml).

## How to use

1. Install and open **Orbstow**. Get your own free key at [my.telegram.org](https://my.telegram.org/apps) as the app
   explains, and sign in with the QR code or your phone number.
2. Click **Install** once, so that Windows can show the drive. The two programs it needs come with Orbstow.
3. **Create a drive**, choose its letter, and use it like any other drive.

Closing the window keeps the app next to the clock and your drives connected. Right-click the icon there to quit.

## Features

- **Real drive letters.** Works in Explorer and in every program. Copies land on your disk first and are uploaded in
  the background, also after a restart or a lost connection.
- **Folder backup.** Choose folders of this PC, such as Pictures. New and changed files go to your drive on their own, and
  deleted ones stay there unless you choose otherwise.
- **Share with a link.** Right-click any file or folder on this PC and send the link. Others watch, read or download it in
  any browser. Set a password, an end date or a download limit, and see who opened it, when and for how long.
  Windows 11 hides the entry under "Show more options". **Full right-click menu** in the settings shows it at once.
- **Your files in any browser.** At another computer, open your own page, type your password, and drop files on it or use
  your drives as in Explorer. Changes show on both sides without reloading.
- **Files of any size.** Large files are split into parts and shown as one file. You can skip through videos without
  downloading them first.
- **Folders are channels.** Each folder at the top of a drive has its own private channel, and all channels of a drive
  are grouped in one Telegram folder.
- **The same on all your PCs.** Sign in, and your drives, names and settings are there. If a letter is taken on a PC, the
  drive uses another one there.
- **Several drives, accounts and PCs.** A drive can use one account or spread its folders over all of them. Changes
  from two PCs are merged. If both changed the same file, you choose which version to keep.
- **Safe against loss.** Telegram keeps a second copy of each file in another channel, without a second upload. Older
  versions stay for 30 days, deleted files go to a Trash, and a drive can be brought back from Telegram alone.
- **A new PC in a minute.** Type a name and a code. It comes from your signed-in PC, or from
  your own bot in Telegram. A setup file works too.
- **Optional encryption.** AES-256-GCM on your PC, before anything is sent.
- **Chats as folders.** Files from your chats can appear on a drive without being copied.
- **Updates.** The app tells you about new versions, and can install them on its own.
- **Private.** No telemetry. The app only talks to Telegram, to GitHub to look for updates (you can turn that off), and to
  your own Cloudflare account if you turn on sharing. If you choose a name for your address, also to the project's
  service for names.

### Sharing

Links need a place on the web. Orbstow uses a free [Cloudflare](https://www.cloudflare.com) account that belongs to you:
open **Settings → Sharing**, create a token on the page that opens, and paste it. The app installs its service there and
creates a Telegram bot that may only read the channel with your shared files. Visitors never see your Telegram
account, and nobody else's server is involved, unless you choose a name.

**An address with your name**, such as `your-name.orbstow-share.workers.dev`, is optional. Visits then pass through the
project's Cloudflare account on the way to yours. It stores which name leads to which service, and nothing about visits or
files, but the traffic runs through it. Its free plan is shared by everybody with a name. The address without a name always
works too.

**Your files in any browser** is off until you choose a password for it. The bot is then let into the channels of your
drives that are not encrypted, and your Cloudflare account keeps the names of the files there. Turning it off takes both
back. Use a password that you have nowhere else: whoever has it can open, change and delete these files. Deleted files go
to the Trash.

- Anyone with the link can open it, so use a password for anything private. *View only* hides the download button, but
  cannot stop someone who really wants a copy.
- You see the visits of a link with device, browser and rough place. The page tells visitors so, and no full IP address is
  kept.
- Cloudflare's free plan is made for sharing with people you know, not for running a public video site. Publicly sharing
  films or music that is not yours can cost you your Cloudflare and Telegram accounts.
- Browsers cannot play every format. AVI, WMV, MPG and WMA get an MP4 copy; FLV and some DVD films can only be downloaded.

## Please read this first

- **Keep a second copy of important files.** Telegram's storage is generous, but not a guaranteed backup. Telegram can
  change its limits or restrict an account at any time.
- **Speed and pauses.** Telegram decides how fast you can upload and may ask for pauses. Orbstow waits and continues.
- **Encrypted drives need their passphrase** on every new PC. Nobody can reset it.
- **The second copy is on Telegram as well.** It helps when a message or a channel is lost, not when the account is.
- **Don't delete the drive's channels in Telegram.** They hold your files.

## FAQ

<details><summary><b>Can other people see my files?</b></summary>

No. The channels are private and only you are in them. Telegram itself stores the files on its servers and could
technically read them. Turn on encryption for a drive if you don't want that.
</details>

<details><summary><b>Is my Telegram account safe?</b></summary>

The app signs in like any other Telegram app, directly with Telegram. The sign-in is encrypted with Windows data
protection and never leaves your PC. You can end it at any time in Telegram under Settings → Devices. Use the drive for
your own files and follow Telegram's rules; accounts that send masses of data or forbidden content can be restricted.
</details>

<details><summary><b>What happens when I rename, move or edit a file?</b></summary>

Renaming and moving is done on Telegram, without uploading the file again. When you edit a file, that file is uploaded
once more and the version before is kept for 30 days. If a name is taken, Orbstow asks or keeps both files.
</details>

<details><summary><b>How large can files be?</b></summary>

There is no limit in Orbstow. Telegram accepts up to 2 GB per message, so larger files are split automatically.
</details>

<details><summary><b>What happens when I uninstall it?</b></summary>

Your files stay in Telegram. Install Orbstow again, sign in and choose **Restore a drive**. Before uninstalling, look
at the **Activity** page to make sure that all uploads are done.
</details>

<details><summary><b>What are WinFsp and rclone?</b></summary>

[WinFsp](https://winfsp.dev) lets Windows show a drive that isn't a disk, and [rclone](https://rclone.org) opens and saves its files.
Both are free, widely used and included in the installer.
</details>

## Build from source

See [CONTRIBUTING.md](CONTRIBUTING.md). `crates/td-core` is the engine (Rust), `src-tauri` the window and the tray icon
([Tauri](https://tauri.app)),`ui` the interface (React), and `share` the service for links (Cloudflare Workers).

## More from PiCode Development

Orbstow is one of a growing set of free, privacy-respecting apps by PiCode Development, like
[Chromecast Audio for Windows](https://saivaibhavv.github.io/Chrome-Cast-For-Windows/) and [UtiloKit](https://utilokit.com).
See them all at **[saivaibhavv.github.io/picode-apps](https://saivaibhavv.github.io/picode-apps/)**.

## Contributing

Bug reports and pull requests are welcome, see [CONTRIBUTING.md](CONTRIBUTING.md). Please report security issues
privately as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE) © 2026 **PiCode Development** · created by **Vaibhav Dewangan**. Other software used is listed in
[THIRD-PARTY.md](THIRD-PARTY.md).

*Telegram is a trademark of its owner. Orbstow is not affiliated with Telegram.*
