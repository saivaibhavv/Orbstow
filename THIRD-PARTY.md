# Third-party software

Orbstow is MIT licensed. The installer also contains these two programs, unchanged:

- **WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos.**
  <https://github.com/winfsp/winfsp>. GPLv3 with a special exception for free and open-source software, see
  <https://github.com/winfsp/winfsp/blob/master/License.txt>.
- **rclone, Copyright (C) Nick Craig-Wood.** <https://rclone.org>. MIT license, see
  <https://github.com/rclone/rclone/blob/master/COPYING>.

The app is built with, among others:

- [grammers](https://codeberg.org/Lonami/grammers), a Telegram client library (MIT or Apache-2.0)
- [Tauri](https://tauri.app) (MIT or Apache-2.0), [axum](https://github.com/tokio-rs/axum) (MIT) and
  [SQLite](https://sqlite.org) (public domain)
- [React](https://react.dev) (MIT) and [Tailwind CSS](https://tailwindcss.com) (MIT)
- [Knowns UI](https://knowns-ui.com) (MIT), see [ui/src/knowns/LICENSE](ui/src/knowns/LICENSE)
- border-beam, distortion-waves and liquid-gooey from [Libraries.dev](https://libraries.dev) (MIT)
- [Lucide](https://lucide.dev) icons (ISC)
- On the website: the [Geist](https://github.com/vercel/geist-font) font (OFL-1.1) and two [Phosphor](https://phosphoricons.com) icons (MIT)

`Cargo.lock` and `ui/package-lock.json` name every dependency and its version.

Telegram is a trademark of its owner. Orbstow is independent and not affiliated with or endorsed by Telegram.
