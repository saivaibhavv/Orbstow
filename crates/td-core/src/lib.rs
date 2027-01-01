//! Core of Orbstow: file index, uploads, streaming reads, Telegram access and Windows mounts.

pub mod adding;
pub mod backup;
pub mod captions;
pub mod cloudflare;
pub mod config;
pub mod crypto;
pub mod db;
pub mod devices;
pub mod drive;
pub mod drives;
pub mod engine;
pub mod error;
pub mod folders;
pub mod imports;
pub mod index;
pub mod login_code;
pub mod mount;
pub mod pairing;
pub mod pc_folders;
pub mod reads;
pub mod safety;
pub mod secrets;
pub mod setup;
pub mod sharing;
pub mod storage;
pub mod telegram;
pub mod telemetry;
pub mod transcode;
pub mod uploads;
pub mod util;
pub mod webdav;

pub use error::{TdError, TdResult};
