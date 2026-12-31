//! Core of Orbstow: file index, uploads, streaming reads, Telegram access and Windows mounts.

pub mod backup;
pub mod captions;
pub mod config;
pub mod crypto;
pub mod db;
pub mod drive;
pub mod drives;
pub mod engine;
pub mod error;
pub mod folders;
pub mod imports;
pub mod index;
pub mod mount;
pub mod reads;
pub mod secrets;
pub mod storage;
pub mod telegram;
pub mod telemetry;
pub mod uploads;
pub mod util;
pub mod webdav;

pub use error::{TdError, TdResult};
