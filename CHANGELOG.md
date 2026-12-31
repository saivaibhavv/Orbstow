# Changelog

## Unreleased

## 0.3.0

The first public release, with a new name: TelegramDrive is now **Orbstow**. Data of the earlier version is taken over.

- New logo, and a website: <https://saivaibhavv.github.io/Orbstow/>
- The installer brings rclone and WinFsp along, so nothing else has to be downloaded.
- The app tells you about new versions and installs them when you say so. Updates are signed.
- Files saved just before the app ends always reach Telegram after the next start.
- Connecting a drive waits when Windows is busy, and can be cancelled.
- The window uses far less processor time while it is open.
- Telegram folders of removed drives no longer come back.
- New engine for uploads: files are accepted at disk speed, survive restarts and continue where they stopped.
- Several PCs can use the same drive. Changes are merged, and conflicts are shown.
- Drives can be restored from Telegram, with folders, names and dates.
- A Trash, and folders or channels deleted in Telegram are noticed.
- Files are moved between channels on Telegram without uploading them again.
- Videos and other large files start faster, and skipping through them is quick.
- The sign-in is encrypted with Windows data protection. Earlier versions cannot read it afterwards.
- New interface with file browser, search, chats, upload queue and settings per drive.
- The app stays next to the clock, can start with Windows and reconnects drives on its own.

## 0.1.0

- First version, as TelegramDrive.
