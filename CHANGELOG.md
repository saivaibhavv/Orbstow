# Changelog

## 1.0.0

**Folder backup**

- Choose folders of this PC, such as Pictures or Documents. New and changed files go to your drive on their own, within seconds.
- Files you delete on the PC stay in the backup, unless you choose that they go to the Trash of the drive as well.
- Moved, renamed and copied files are not uploaded again. Changed files keep their older versions.
- Files that are in use or not readable are listed with the reason and tried again.

**Sharing**

- Share any file or folder of this PC, not only files on a drive. The link works at once: its page shows the progress and opens the file when the upload is done.
- **Share with Orbstow** is now in the right-click menu of every file and folder. Version 0.4.0 showed it only on your drives.
- Windows 11 puts such entries under "Show more options". The new switch **Full right-click menu** under Settings, Sharing shows them at once.
- See who opened a link: when and for how long, with which device and browser, from about where, and what was watched or downloaded. Visitors are told about it on the page, and only a shortened IP address is kept.
- The page has a new look, with a new player, new viewers for photos, PDF files and text, and folders with previews, search and sorting.
- Changes appear on open pages without reloading.
- The share window is new, with a calendar and time for the end of a link, and a QR code.
- New addresses use your Telegram name. The app asks before you change to another Cloudflare account, because old links would stop working. Your saved set-up is deleted from the account you leave.
- Helper files of Windows and macOS no longer appear in shared folders.
- A download that continues never mixes two versions of a very large file.
- Long downloads go on when Telegram does not answer in time once, instead of stopping with an error.

**Sign in without your other PC**

- Your own bot can send a code to your Telegram. With it, a new PC gets everything you have set up.

**The same on all your PCs**

- Every PC with your account shows the same drives with the same names and colours. A new name reaches the other PCs on its own.
- If a letter is already taken on a PC, the drive gets the next free one there. Drives you remove from a PC stay away from it.
- You type your Telegram app, Cloudflare token and settings only once. They are kept locked in your own Cloudflare account and come back with every sign-in: with a code, a setup file, a phone number or a QR code.
- A code from another PC and a setup file also open encrypted drives. For the other ways to sign in, you can switch that on under Settings, Accounts.

## 0.4.0

**Sharing**

- Right-click a file or folder on your drive and choose **Share with Orbstow** (on Windows 11 under "Show more options"). You get a link that opens in any browser.
- Visitors get a player for videos and music, a viewer for PDF files, photos and text, and a normal download. Folders can be downloaded as one ZIP file.
- Each link can have a password, an end date, a download limit, or be view only. The new **Shared** page lists all links with their visits and switches them off.
- MKV, MOV and TS films play in the browser without waiting. For AVI, WMV, MPG and WMA, Windows makes an MP4 copy.
- Renamed, moved and edited files keep their link. Files of encrypted drives are shared as a readable copy, but only after you agree.
- Links run on your own free Cloudflare account, and sharing stays off until you connect it. The app installs and updates the service there.

**Keeping files safe**

- If one PC was off while another one changed the same drive, its newer files could disappear from the list. This is fixed.
- Telegram keeps a second copy of every file in another private channel, made there without uploading again. A lost message is replaced from it.
- Older versions of a changed file are kept for 30 days and can be brought back.
- Uploads are compared with a checksum. A damaged or half-written file is never sent, and wrong clocks no longer decide which file is newer.
- Renaming and moving never uploads a file again.

**New PC**

- **Show a code** under Settings, Accounts signs in another PC with a name and a code, including your settings and the list of drives.
- Or save a setup file and open it there. It is locked with a password.
- Every installation uses your own Telegram app from my.telegram.org. After updating from 0.3, Orbstow asks for it once.

**Also new**

- Add several files or folders at once, with progress, and a question when names are already taken.
- Speed settings are chosen automatically. They can be changed under Advanced.
- Updates can be installed automatically, from the new Updates page in Settings.
- A click on the icon next to the clock opens a small panel with transfers and drives.
- Activity shows downloads as well as uploads. The Trash can be filtered by type, and long lists have "Show more".
- The window fits down to 380 pixels, never opens larger than the screen, and long names no longer run out of it. The installer has the look of the app.
- The sign-in no longer stops with an empty QR code after switching quickly between QR code and phone number.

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
