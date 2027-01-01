//! Telegram access over MTProto.
//!
//! * [`session`]: the signed-in session on disk, sealed for the current Windows user.
//! * [`account`]: connections, retries and sign-in for one account.
//! * [`transfer`]: fast uploads and downloads.
//! * [`storage`]: the [`StorageBackend`](crate::storage::StorageBackend) that drives use.

pub mod account;
pub mod bot;
pub mod session;
pub mod storage;
mod transfer;

pub use account::{AccountClient, CodeOutcome, QrOutcome, UserInfo};
pub use bot::{Bot, BotUser};
pub use session::FileSession;
pub use storage::{AccountPool, DriveStorage};
