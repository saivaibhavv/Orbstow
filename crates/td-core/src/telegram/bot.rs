//! The user's own bot. The share service on Cloudflare reads shared files with it, so the
//! sign-in of the user never leaves this PC.
//!
//! Bots are made by writing to @BotFather, which is how Telegram wants it done.

use std::time::Duration;

use grammers_tl_types as tl;
use rand::Rng;
use serde::{Deserialize, Serialize};

use super::account::AccountClient;
use super::storage::channel_of;
use crate::error::{TdError, TdResult};
use crate::index::ChatRef;

const BOT_NAME: &str = "Orbstow sharing";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    pub username: String,
    /// Whoever has it controls the bot.
    pub token: String,
}

/// A bot as one account sees it.
#[derive(Debug, Clone, Copy)]
pub struct BotUser {
    id: i64,
    access_hash: i64,
}

impl std::fmt::Debug for Bot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Bot({})", self.username)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Token(String),
    AskName,
    AskUsername,
    UsernameTaken,
    /// This account has as many bots as Telegram allows.
    TooMany,
    Wait(u64),
    Other,
}

fn understand(text: &str) -> Reply {
    let token = text.split_whitespace().find(|w| {
        w.split_once(':').is_some_and(|(id, secret)| {
            (6..=14).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_digit())
                && secret.len() >= 30
                && secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    });
    if let Some(t) = token {
        return Reply::Token(t.into());
    }
    let low = text.to_lowercase();
    let number = || {
        let digits = low.split(|c: char| !c.is_ascii_digit()).find(|s| !s.is_empty());
        digits.and_then(|d| d.parse().ok())
    };
    if low.contains("too many attempts") {
        return Reply::Wait(number().unwrap_or(60));
    }
    if low.contains("already taken") || low.contains("already occupied") || low.contains("username is invalid") {
        return Reply::UsernameTaken;
    }
    if low.contains("can't add more than") || low.contains("cannot add more than") || low.contains("more than 20 bots")
    {
        return Reply::TooMany;
    }
    if low.contains("choose a username") {
        return Reply::AskUsername;
    }
    if low.contains("choose a name") {
        return Reply::AskName;
    }
    Reply::Other
}

fn new_username() -> String {
    const LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut r = rand::rng();
    let id: String = (0..12)
        .map(|_| LETTERS[r.random_range(0..LETTERS.len())] as char)
        .collect();
    format!("orbstow_{id}_bot")
}

impl AccountClient {
    async fn user_by_name(&self, username: &str) -> TdResult<(i64, i64)> {
        let req = tl::functions::contacts::ResolveUsername {
            username: username.into(),
            referer: None,
        };
        let tl::enums::contacts::ResolvedPeer::Peer(found) = self.call(&req).await?;
        found
            .users
            .into_iter()
            .find_map(|u| match u {
                tl::enums::User::User(u) => Some((u.id, u.access_hash.unwrap_or(0))),
                _ => None,
            })
            .ok_or_else(|| TdError::NotFound(format!("@{username} was not found on Telegram")))
    }

    async fn write_to(&self, peer: &tl::enums::InputPeer, text: &str) -> TdResult<()> {
        let req = tl::functions::messages::SendMessage {
            no_webpage: true,
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: peer.clone(),
            reply_to: None,
            message: text.into(),
            random_id: rand::rng().random(),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: None,
        };
        self.call(&req).await?;
        Ok(())
    }

    /// Allows a bot to write to this account.
    pub async fn start_bot(&self, username: &str) -> TdResult<()> {
        let (user_id, access_hash) = self.user_by_name(username).await?;
        let peer = tl::types::InputPeerUser { user_id, access_hash }.into();
        self.write_to(&peer, "/start").await
    }

    /// Writes to a bot and returns its answer.
    async fn ask(&self, peer: &tl::enums::InputPeer, text: &str) -> TdResult<String> {
        let last = self.history(peer, 0, 0).await?.first().map_or(0, |m| m.id());
        self.write_to(peer, text).await?;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let answer = self.history(peer, 0, last).await?.into_iter().find_map(|m| match m {
                tl::enums::Message::Message(m) if !m.out => Some(m.message),
                _ => None,
            });
            if let Some(a) = answer {
                return Ok(a);
            }
        }
        Err(TdError::Offline("BotFather does not answer".into()))
    }

    /// Makes a new bot that belongs to this account.
    pub async fn create_bot(&self) -> TdResult<Bot> {
        let (user_id, access_hash) = self.user_by_name("BotFather").await?;
        let father = tl::types::InputPeerUser { user_id, access_hash }.into();
        let (mut text, mut username) = ("/newbot".to_string(), String::new());
        for _ in 0..8 {
            match understand(&self.ask(&father, &text).await?) {
                Reply::Token(token) => return Ok(Bot { username, token }),
                Reply::AskName => text = BOT_NAME.into(),
                Reply::AskUsername | Reply::UsernameTaken => {
                    username = new_username();
                    text = username.clone();
                }
                Reply::TooMany => {
                    return Err(TdError::Storage(
                        "This Telegram account has too many bots. Delete one with @BotFather first.".into(),
                    ))
                }
                Reply::Wait(seconds) => return Err(TdError::FloodWait { seconds }),
                Reply::Other => break,
            }
        }
        // Leaves BotFather ready for other questions.
        let _ = self.ask(&father, "/cancel").await;
        Err(TdError::Storage(
            "BotFather gave an unexpected answer. Try again later.".into(),
        ))
    }

    pub async fn find_bot(&self, username: &str) -> TdResult<BotUser> {
        let (id, access_hash) = self.user_by_name(username).await?;
        Ok(BotUser { id, access_hash })
    }

    /// Lets the bot read a channel, and nothing else of this account.
    pub async fn admit_bot(&self, channel: &ChatRef, username: &str) -> TdResult<()> {
        let bot = self.find_bot(username).await?;
        self.set_bot_rights(channel, bot, true).await
    }

    /// Lets the bot read a channel and send files to it, or takes it out again.
    pub async fn set_bot_rights(&self, channel: &ChatRef, bot: BotUser, admitted: bool) -> TdResult<()> {
        let rights = tl::types::ChatAdminRights {
            change_info: false,
            post_messages: admitted, // for files that are sent from the web page
            edit_messages: false,
            delete_messages: false,
            ban_users: false,
            invite_users: false,
            pin_messages: false,
            add_admins: false,
            anonymous: false,
            manage_call: false,
            other: admitted,
            manage_topics: false,
            post_stories: false,
            edit_stories: false,
            delete_stories: false,
            manage_direct_messages: false,
            manage_ranks: false,
            manage_linked_peers: false,
            manage_welcome_messages: false,
        };
        let req = tl::functions::channels::EditAdmin {
            channel: channel_of(channel)?,
            user_id: tl::types::InputUser {
                user_id: bot.id,
                access_hash: bot.access_hash,
            }
            .into(),
            admin_rights: rights.into(),
            rank: None,
        };
        self.call(&req).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_botfather_are_understood() {
        let token = format!("1234567890:{}", "Ab_-9".repeat(7));
        let done = format!("Done! Congratulations on your new bot.\n\nUse this token to access the HTTP API:\n{token}\nKeep your token secure");
        assert_eq!(understand(&done), Reply::Token(token));
        for (text, reply) in [
            (
                "Alright, a new bot. How are we going to call it? Please choose a name for your bot.",
                Reply::AskName,
            ),
            (
                "Good. Now let's choose a username for your bot. It must end in `bot`.",
                Reply::AskUsername,
            ),
            (
                "Sorry, this username is already taken. Please try something different.",
                Reply::UsernameTaken,
            ),
            (
                "Sorry, too many attempts. Please try again in 540 seconds.",
                Reply::Wait(540),
            ),
            (
                "That I cannot do. You come to me asking for more than 20 bots.",
                Reply::TooMany,
            ),
            ("Meeting at 12:30", Reply::Other),
        ] {
            assert_eq!(understand(text), reply, "{text}");
        }
        let name = new_username();
        assert!(name.len() <= 32 && name.ends_with("_bot"));
    }

    #[test]
    fn the_token_is_never_printed() {
        let b = Bot {
            username: "x_bot".into(),
            token: "secret".into(),
        };
        assert!(!format!("{b:?}").contains("secret"));
    }
}
