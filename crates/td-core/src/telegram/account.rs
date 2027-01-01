//! One Telegram account: its connections, request retries, and sign-in.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::{Client, SignInError};
use grammers_mtsender::{ConnectionParams, InvocationError, NoRetries, RpcError, SenderPool};
use grammers_session::updates::UpdatesLike;
use grammers_session::Session;
use grammers_tl_types as tl;
use rand::Rng;
use tokio::sync::Notify;
use tokio::task::AbortHandle;

use super::session::FileSession;
use super::transfer::Transfers;
use crate::error::{TdError, TdResult};
use crate::storage::FloodWaitState;
use crate::util::now_ms;

/// Files travel over separate connections, so a large copy never delays folder operations.
const TRANSFER_LANES: usize = 3;
const CALL_TIMEOUT: Duration = Duration::from_secs(45);
/// Waits up to this long are absorbed here; longer ones are reported to the caller.
const MAX_SILENT_WAIT: u64 = 30;

/// Why a request failed, before it is turned into a [`TdError`].
#[derive(Debug)]
pub(crate) enum Fail {
    Rpc(RpcError),
    Offline(String),
    Flood(u64),
}

impl Fail {
    pub fn is(&self, name: &str) -> bool {
        matches!(self, Fail::Rpc(e) if e.is(name))
    }
}

impl From<Fail> for TdError {
    fn from(f: Fail) -> Self {
        match f {
            Fail::Offline(why) => TdError::Offline(why),
            Fail::Flood(seconds) => TdError::FloodWait { seconds },
            Fail::Rpc(e) if is_signed_out(&e) => {
                TdError::AuthRequired("This Telegram account was signed out. Sign in again.".into())
            }
            Fail::Rpc(e) => match e.name.as_str() {
                "CHANNEL_INVALID"
                | "CHANNEL_PRIVATE"
                | "PEER_ID_INVALID"
                | "CHAT_ID_INVALID"
                | "CHAT_WRITE_FORBIDDEN"
                | "CHAT_ADMIN_REQUIRED" => TdError::ChannelMissing(e.name),
                "CHANNELS_TOO_MUCH" | "CHANNELS_ADMIN_PUBLIC_TOO_MUCH" | "USER_RESTRICTED" => TdError::ChannelLimit,
                "PEER_FLOOD" => TdError::PermissionDenied(
                    "Telegram limits this account at the moment. Write to @SpamBot on Telegram to see why.".into(),
                ),
                "BOTS_TOO_MUCH" | "ADMINS_TOO_MUCH" | "USERS_TOO_MUCH" => {
                    TdError::PermissionDenied("Telegram allows no more members or bots in this channel".into())
                }
                "API_ID_INVALID" | "API_ID_PUBLISHED_FLOOD" => TdError::InvalidInput(
                    "Telegram does not accept these app credentials. Check both values on my.telegram.org.".into(),
                ),
                "PHONE_NUMBER_INVALID" => TdError::InvalidInput("Telegram does not recognise this phone number".into()),
                "PHONE_NUMBER_BANNED" => TdError::PermissionDenied("Telegram has banned this phone number".into()),
                _ => TdError::Storage(format!("Telegram refused the request ({})", e.name)),
            },
        }
    }
}

/// Telegram itself had no answer in time (`-503 Timeout`), which long downloads meet now and then.
/// As with a lost reply, nobody knows whether the request was carried out.
fn is_late(e: &RpcError) -> bool {
    matches!(e.code.abs(), 502..=504)
}

fn is_signed_out(e: &RpcError) -> bool {
    (e.code == 401 && e.name != "SESSION_PASSWORD_NEEDED") || e.name == "AUTH_KEY_DUPLICATED"
}

/// One connection per data centre. It is replaced when it stops answering.
pub(crate) struct Lane {
    session: Arc<FileSession>,
    api_id: i32,
    current: Mutex<(Client, AbortHandle)>,
    timeouts: AtomicU32,
    updates: Option<Arc<Updates>>,
}

/// What the update stream of the main connection tells us.
#[derive(Default)]
pub(crate) struct Updates {
    login_accepted: AtomicBool,
    /// Channels in which something changed, possibly from another device.
    changed: Mutex<HashSet<i64>>,
    pub notify: Notify,
}

impl Updates {
    fn take(&self, u: UpdatesLike) {
        let UpdatesLike::Updates(u) = u else { return };
        let list = match u {
            tl::enums::Updates::Updates(u) => u.updates,
            tl::enums::Updates::Combined(u) => u.updates,
            tl::enums::Updates::UpdateShort(u) => vec![u.update],
            _ => return,
        };
        for u in list {
            let channel = match u {
                tl::enums::Update::LoginToken => {
                    self.login_accepted.store(true, Ordering::Relaxed);
                    continue;
                }
                tl::enums::Update::DeleteChannelMessages(d) => d.channel_id,
                tl::enums::Update::Channel(c) => c.channel_id,
                tl::enums::Update::NewChannelMessage(m) => match m.message {
                    tl::enums::Message::Message(m) => match m.peer_id {
                        tl::enums::Peer::Channel(c) => c.channel_id,
                        _ => continue,
                    },
                    _ => continue,
                },
                _ => continue,
            };
            self.changed.lock().unwrap().insert(channel);
            self.notify.notify_waiters();
        }
    }

    pub fn take_changed(&self) -> HashSet<i64> {
        std::mem::take(&mut self.changed.lock().unwrap())
    }
}

impl Lane {
    fn new(session: Arc<FileSession>, api_id: i32, updates: Option<Arc<Updates>>) -> Self {
        let current = Mutex::new(Self::connect(&session, api_id, updates.clone()));
        Self {
            session,
            api_id,
            current,
            timeouts: AtomicU32::new(0),
            updates,
        }
    }

    fn connect(session: &Arc<FileSession>, api_id: i32, updates: Option<Arc<Updates>>) -> (Client, AbortHandle) {
        let params = ConnectionParams {
            device_model: "Orbstow for Windows".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            retry_policy: Box::new(NoRetries), // `Account::call` decides, because it knows the request
            ..Default::default()
        };
        let pool = SenderPool::with_configuration(session.clone(), api_id, params);
        let task = tokio::spawn(pool.runner.run()).abort_handle();
        if let Some(sink) = updates {
            let mut rx = pool.updates;
            tokio::spawn(async move {
                while let Some(u) = rx.recv().await {
                    sink.take(u);
                }
            });
        }
        (Client::new(pool.handle), task)
    }

    pub fn client(&self) -> Client {
        let mut current = self.current.lock().unwrap();
        // The task only ends by itself when something went badly wrong inside the library.
        if current.1.is_finished() {
            tracing::warn!("A Telegram connection ended unexpectedly and is replaced");
            *current = Self::connect(&self.session, self.api_id, self.updates.clone());
        }
        current.0.clone()
    }

    /// Requests queue behind a connection attempt, so one that hangs must be thrown away.
    fn on_timeout(&self) {
        if self.timeouts.fetch_add(1, Ordering::Relaxed) >= 1 {
            self.timeouts.store(0, Ordering::Relaxed);
            let fresh = Self::connect(&self.session, self.api_id, self.updates.clone());
            let old = std::mem::replace(&mut *self.current.lock().unwrap(), fresh);
            old.1.abort();
        }
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.current.lock().unwrap().1.abort();
    }
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub user_id: i64,
    pub name: String,
    pub phone: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone)]
pub enum CodeOutcome {
    SignedIn(UserInfo),
    PasswordRequired { hint: Option<String> },
}

#[derive(Debug, Clone)]
pub enum QrOutcome {
    Waiting { url: String, expires_ms: i64 },
    PasswordRequired { hint: Option<String> },
    SignedIn(UserInfo),
}

#[derive(Default)]
struct PendingLogin {
    code: Option<LoginToken>,
    password: Option<PasswordToken>,
    qr: Option<(String, i64)>,
}

pub struct AccountClient {
    session: Arc<FileSession>,
    api_id: i32,
    api_hash: String,
    main: Lane,
    lanes: Vec<Lane>,
    next_lane: AtomicUsize,
    /// Data centres this account's authorization was copied to.
    ready_dcs: tokio::sync::Mutex<HashSet<i32>>,
    flood: Mutex<FloodWaitState>,
    /// Telegram counts each kind of request on its own. Asking again before the end helps nobody, and new
    /// channels can be refused for a day while files still go through.
    waits: Waits,
    signed_out: AtomicBool,
    pending: tokio::sync::Mutex<PendingLogin>,
    pub(crate) updates: Arc<Updates>,
    pub(crate) transfers: Transfers,
}

fn classify(e: InvocationError) -> Fail {
    match e {
        // FLOOD_WAIT, FLOOD_PREMIUM_WAIT and SLOWMODE_WAIT all carry the seconds.
        InvocationError::Rpc(e) if e.code == 420 => Fail::Flood(e.value.unwrap_or(5) as u64),
        InvocationError::Rpc(e) if is_late(&e) => Fail::Offline("no answer in time".into()),
        InvocationError::Rpc(e) => Fail::Rpc(e),
        InvocationError::Session(e) => Fail::Offline(format!("session file: {e}")),
        e => Fail::Offline(e.to_string()),
    }
}

/// A little more than asked, and not the same for all who wait.
async fn pause(seconds: u64) {
    let more = rand::rng().random_range(200..900);
    tokio::time::sleep(Duration::from_secs(seconds) + Duration::from_millis(more)).await;
}

/// Until when each kind of request is refused, by the name of its type.
#[derive(Default)]
struct Waits(Mutex<HashMap<&'static str, FloodWaitState>>);

impl Waits {
    fn left<R>(&self) -> u64 {
        let all = self.0.lock().unwrap();
        all.get(std::any::type_name::<R>())
            .map_or(0, FloodWaitState::remaining_seconds)
    }

    fn note<R>(&self, seconds: u64) {
        let mut all = self.0.lock().unwrap();
        all.entry(std::any::type_name::<R>()).or_default().record(seconds);
    }
}

impl AccountClient {
    /// Prepares an account. Connections are made on first use, so this works offline.
    pub fn open(session_path: &Path, api_id: i32, api_hash: &str) -> TdResult<Arc<Self>> {
        let session = Arc::new(FileSession::open(session_path)?);
        let updates = Arc::new(Updates::default());
        Ok(Arc::new(Self {
            main: Lane::new(session.clone(), api_id, Some(updates.clone())),
            lanes: (0..TRANSFER_LANES)
                .map(|_| Lane::new(session.clone(), api_id, None))
                .collect(),
            session,
            api_id,
            api_hash: api_hash.into(),
            next_lane: AtomicUsize::new(0),
            ready_dcs: Default::default(),
            flood: Default::default(),
            waits: Waits::default(),
            signed_out: AtomicBool::new(false),
            pending: Default::default(),
            updates,
            transfers: Transfers::default(),
        }))
    }

    /// Direct access, for the live check to remove what it created.
    #[doc(hidden)]
    pub fn raw(&self) -> Client {
        self.main.client()
    }

    pub fn flood_wait(&self) -> FloodWaitState {
        self.flood.lock().unwrap().clone()
    }

    /// Telegram rejected the session, for example because the user ended it on another device.
    pub fn is_signed_out(&self) -> bool {
        self.signed_out.load(Ordering::Relaxed)
    }

    // ── Requests ─────────────────────────────────────────────────────────────

    /// Sends a request that is safe to repeat.
    pub(crate) async fn call<R: tl::RemoteCall>(&self, req: &R) -> Result<R::Return, Fail> {
        self.call_on(&self.main, None, req, CALL_TIMEOUT, 3).await
    }

    /// Sends a request that must not run twice. A lost reply is reported as `Offline`.
    pub(crate) async fn call_once<R: tl::RemoteCall>(&self, req: &R) -> Result<R::Return, Fail> {
        self.call_on(&self.main, None, req, CALL_TIMEOUT, 1).await
    }

    /// How long this account cannot make channels.
    pub(crate) fn channel_wait(&self) -> u64 {
        self.waits.left::<tl::functions::channels::CreateChannel>()
    }

    /// Sends part of a file over the next transfer connection.
    pub(crate) async fn transfer<R: tl::RemoteCall>(&self, dc: Option<i32>, req: &R) -> Result<R::Return, Fail> {
        let lane = &self.lanes[self.next_lane.fetch_add(1, Ordering::Relaxed) % self.lanes.len()];
        if let Some(dc) = dc {
            self.prepare_dc(dc).await?;
        }
        // Generous, because several blocks share a possibly slow line.
        self.call_on(lane, dc, req, Duration::from_secs(120), 4).await
    }

    async fn call_on<R: tl::RemoteCall>(
        &self,
        lane: &Lane,
        dc: Option<i32>,
        req: &R,
        timeout: Duration,
        attempts: u32,
    ) -> Result<R::Return, Fail> {
        let (mut attempt, mut waits) = (0, 0);
        loop {
            match self.waits.left::<R>() {
                0 => {}
                s if s <= MAX_SILENT_WAIT && waits < 4 => {
                    waits += 1;
                    pause(s).await;
                    continue;
                }
                s => return Err(Fail::Flood(s)),
            }
            let client = lane.client();
            let sent = async {
                match dc {
                    Some(dc) => client.invoke_in_dc(dc, req).await,
                    None => client.invoke(req).await,
                }
            };
            let fail = match tokio::time::timeout(timeout, sent).await {
                Ok(Ok(r)) => {
                    lane.timeouts.store(0, Ordering::Relaxed);
                    return Ok(r);
                }
                Ok(Err(e)) => classify(e),
                Err(_) => {
                    lane.on_timeout();
                    Fail::Offline("no answer".into())
                }
            };
            match fail {
                // The request was refused, not executed, so repeating it is always safe. The wait
                // is at the start of the next round, for everybody who asks the same.
                Fail::Flood(s) => {
                    self.note_wait::<R>(s);
                    // Without a time it must not go on forever.
                    if s == 0 {
                        attempt += 1;
                        if attempt >= attempts {
                            return Err(Fail::Flood(1));
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
                Fail::Offline(_) if attempt + 1 < attempts => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(400 << attempt)).await;
                }
                Fail::Rpc(ref e) if e.code == 500 && attempt + 1 < attempts => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                fail => {
                    if matches!(&fail, Fail::Rpc(e) if is_signed_out(e)) && dc.is_none() {
                        self.signed_out.store(true, Ordering::Relaxed);
                    }
                    return Err(fail);
                }
            }
        }
    }

    fn note_wait<R>(&self, seconds: u64) {
        self.waits.note::<R>(seconds);
        // Without new channels, files still go to those that are there. So it is no trouble of the whole drive.
        let name = std::any::type_name::<tl::functions::channels::CreateChannel>;
        if std::any::type_name::<R>() != name() {
            self.flood.lock().unwrap().record(seconds);
        }
    }

    /// Other data centres need a copy of the authorization before they serve files.
    async fn prepare_dc(&self, dc: i32) -> Result<(), Fail> {
        // The lock also makes one connection create the key that all others then share.
        let mut ready = self.ready_dcs.lock().await;
        if ready.contains(&dc) || self.session.home_dc_id().is_ok_and(|h| h == dc) {
            return Ok(());
        }
        let tl::enums::auth::ExportedAuthorization::Authorization(a) = self
            .call(&tl::functions::auth::ExportAuthorization { dc_id: dc })
            .await?;
        let import = tl::functions::auth::ImportAuthorization {
            id: a.id,
            bytes: a.bytes,
        };
        self.call_on(&self.main, Some(dc), &import, CALL_TIMEOUT, 1).await?;
        ready.insert(dc);
        Ok(())
    }

    pub(crate) async fn forget_dc(&self, dc: i32) {
        self.ready_dcs.lock().await.remove(&dc);
    }

    /// Round trip to Telegram in milliseconds.
    pub async fn ping_ms(&self) -> TdResult<u64> {
        let t = std::time::Instant::now();
        let ping = tl::functions::Ping { ping_id: now_ms() };
        self.call_on(&self.main, None, &ping, Duration::from_secs(10), 1)
            .await?;
        Ok(t.elapsed().as_millis() as u64)
    }

    pub(crate) async fn server_time_ms(&self) -> TdResult<i64> {
        let tl::enums::updates::State::State(s) = self.call(&tl::functions::updates::GetState {}).await?;
        Ok(s.date as i64 * 1000)
    }

    // ── Sign-in ──────────────────────────────────────────────────────────────

    /// The signed-in user, or `None` when this session is not signed in.
    pub async fn me(&self) -> TdResult<Option<UserInfo>> {
        let req = tl::functions::users::GetUsers {
            id: vec![tl::enums::InputUser::UserSelf],
        };
        match self.call(&req).await {
            Ok(users) => {
                self.signed_out.store(false, Ordering::Relaxed);
                // Asking for the state makes Telegram send updates to this connection.
                let _ = self.call(&tl::functions::updates::GetState {}).await;
                Ok(users.into_iter().find_map(user_info))
            }
            Err(Fail::Rpc(e)) if is_signed_out(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn send_code(&self, phone: &str) -> TdResult<()> {
        let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
        if !(7..=15).contains(&digits.len()) {
            return Err(TdError::InvalidInput(
                "Enter the phone number with its country code, for example +91 98765 43210".into(),
            ));
        }
        let client = self.main.client();
        let phone = format!("+{digits}");
        let sent = client.request_login_code(&phone, &self.api_hash);
        let token = self.within(sent).await?.map_err(classify)?;
        *self.pending.lock().await = PendingLogin {
            code: Some(token),
            ..Default::default()
        };
        Ok(())
    }

    pub async fn verify_code(&self, code: &str) -> TdResult<CodeOutcome> {
        let code: String = code.chars().filter(char::is_ascii_digit).collect();
        if code.len() < 4 {
            return Err(TdError::InvalidInput("Enter the code that Telegram sent you".into()));
        }
        let mut p = self.pending.lock().await;
        let token = p
            .code
            .take()
            .ok_or_else(|| TdError::InvalidInput("Request a new code first".into()))?;
        let client = self.main.client();
        let r = self.within(client.sign_in(&token, &code)).await;
        match r {
            Ok(Ok(user)) => Ok(CodeOutcome::SignedIn(self.signed_in(user.raw).await?)),
            Ok(Err(SignInError::PasswordRequired(t))) => {
                let hint = t.hint().map(Into::into);
                p.password = Some(t);
                Ok(CodeOutcome::PasswordRequired { hint })
            }
            Ok(Err(SignInError::InvalidCode)) => {
                p.code = Some(token); // lets the user correct a typing mistake
                Err(TdError::InvalidInput("That code is not correct".into()))
            }
            Ok(Err(SignInError::SignUpRequired)) => Err(TdError::InvalidInput(
                "This number has no Telegram account yet. Create one in the Telegram app first.".into(),
            )),
            Ok(Err(SignInError::InvalidPassword(_))) => Err(TdError::InvalidInput("Start the sign-in again".into())),
            Ok(Err(SignInError::Other(e))) => {
                if e.is("PHONE_CODE_EXPIRED") {
                    return Err(TdError::InvalidInput("The code has expired. Request a new one.".into()));
                }
                p.code = Some(token);
                Err(classify(e).into())
            }
            Err(e) => {
                p.code = Some(token);
                Err(e)
            }
        }
    }

    pub async fn verify_password(&self, password: &str) -> TdResult<UserInfo> {
        let mut p = self.pending.lock().await;
        let token = p
            .password
            .take()
            .ok_or_else(|| TdError::InvalidInput("Start the sign-in again".into()))?;
        let client = self.main.client();
        match self.within(client.check_password(token, password)).await? {
            Ok(user) => self.signed_in(user.raw).await,
            Err(SignInError::InvalidPassword(t)) => {
                p.password = Some(t);
                Err(TdError::InvalidInput("That password is not correct".into()))
            }
            Err(SignInError::Other(e)) => {
                let fail = classify(e);
                // The check used up the challenge. A fresh one lets the user try again.
                p.password = self.password_challenge().await.ok();
                Err(fail.into())
            }
            Err(e) => Err(TdError::Storage(e.to_string())),
        }
    }

    /// The request inside the address of a QR code.
    pub fn request_in(url: &str) -> Option<Vec<u8>> {
        URL_SAFE_NO_PAD.decode(url.split_once("token=")?.1).ok()
    }

    /// Lets another PC in, as a phone does when it reads the QR code there.
    pub async fn confirm_login(&self, token: Vec<u8>) -> TdResult<()> {
        self.call(&tl::functions::auth::AcceptLoginToken { token }).await?;
        Ok(())
    }

    async fn password_challenge(&self) -> TdResult<PasswordToken> {
        let p: tl::types::account::Password = self.call(&tl::functions::account::GetPassword {}).await?.into();
        Ok(PasswordToken::new(p))
    }

    /// Call every second or two while the QR code is on screen.
    pub async fn poll_qr(&self) -> TdResult<QrOutcome> {
        let mut p = self.pending.lock().await;
        let accepted = self.updates.login_accepted.swap(false, Ordering::Relaxed);
        if let Some((url, expires_ms)) = p.qr.clone().filter(|(_, e)| !accepted && *e > now_ms() + 2_000) {
            return Ok(QrOutcome::Waiting { url, expires_ms });
        }
        let export = tl::functions::auth::ExportLoginToken {
            api_id: self.api_id,
            api_hash: self.api_hash.clone(),
            except_ids: Vec::new(),
        };
        let mut reply = self.call(&export).await;
        if let Ok(tl::enums::auth::LoginToken::MigrateTo(m)) = reply {
            self.session
                .set_home_dc_id(m.dc_id)
                .await
                .map_err(|e| TdError::Storage(e.to_string()))?;
            let import = tl::functions::auth::ImportLoginToken { token: m.token };
            reply = self.call_on(&self.main, Some(m.dc_id), &import, CALL_TIMEOUT, 1).await;
        }
        match reply {
            Ok(tl::enums::auth::LoginToken::Token(t)) => {
                let url = format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(&t.token));
                // Lifetimes are short, so do not depend on this PC's clock being right.
                let expires_ms = now_ms() + 25_000;
                p.qr = Some((url.clone(), expires_ms));
                Ok(QrOutcome::Waiting { url, expires_ms })
            }
            Ok(tl::enums::auth::LoginToken::Success(s)) => match s.authorization {
                tl::enums::auth::Authorization::Authorization(a) => {
                    Ok(QrOutcome::SignedIn(self.signed_in(a.user).await?))
                }
                _ => Err(TdError::InvalidInput(
                    "Create a Telegram account in the Telegram app first".into(),
                )),
            },
            Ok(tl::enums::auth::LoginToken::MigrateTo(_)) => Err(TdError::Storage(
                "Telegram redirected the sign-in twice. Try again.".into(),
            )),
            Err(f) if f.is("SESSION_PASSWORD_NEEDED") => {
                let t = self.password_challenge().await?;
                let hint = t.hint().map(Into::into);
                p.password = Some(t);
                p.qr = None;
                Ok(QrOutcome::PasswordRequired { hint })
            }
            Err(f) => Err(f.into()),
        }
    }

    async fn signed_in(&self, user: tl::enums::User) -> TdResult<UserInfo> {
        self.signed_out.store(false, Ordering::Relaxed);
        match user_info(user) {
            Some(u) => Ok(u),
            None => self
                .me()
                .await?
                .ok_or_else(|| TdError::AuthRequired("Telegram did not confirm the sign-in".into())),
        }
    }

    async fn within<T>(&self, f: impl Future<Output = T>) -> TdResult<T> {
        tokio::time::timeout(CALL_TIMEOUT, f).await.map_err(|_| {
            self.main.on_timeout();
            TdError::Offline("no answer".into())
        })
    }

    /// Moves the session file to its permanent place.
    pub fn relocate(&self, to: &Path) -> TdResult<()> {
        self.session.relocate(to)
    }

    /// Ends the session on Telegram and deletes it here. Returns whether Telegram confirmed.
    pub async fn sign_out(&self) -> bool {
        let r = self.call_once(&tl::functions::auth::LogOut {}).await;
        self.signed_out.store(true, Ordering::Relaxed);
        self.session.delete();
        r.is_ok()
    }
}

fn user_info(u: tl::enums::User) -> Option<UserInfo> {
    let tl::enums::User::User(u) = u else { return None };
    let full = format!(
        "{} {}",
        u.first_name.unwrap_or_default(),
        u.last_name.unwrap_or_default()
    );
    let username = u.username;
    let name = match (full.trim(), username.clone()) {
        ("", Some(n)) => format!("@{n}"),
        ("", None) => "Telegram user".into(),
        (n, _) => n.into(),
    };
    Some(UserInfo {
        user_id: u.id,
        name,
        phone: u.phone.map(|p| format!("+{p}")),
        username,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_wait_for_new_channels_is_kept_and_stops_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let acc = AccountClient::open(&dir.path().join("a.session"), 1, "x").unwrap();
        acc.note_wait::<tl::functions::channels::CreateChannel>(66_517);
        assert_eq!(acc.flood_wait().remaining_seconds(), 0);
        assert_eq!(acc.waits.left::<tl::functions::messages::SendMedia>(), 0);

        let req = tl::functions::channels::CreateChannel {
            broadcast: true,
            megagroup: false,
            for_import: false,
            forum: false,
            title: "x".into(),
            about: String::new(),
            geo_point: None,
            address: None,
            ttl_period: None,
        };
        // At once, so Telegram was not asked.
        let again = tokio::time::timeout(Duration::from_millis(200), acc.call_once(&req)).await;
        assert!(matches!(again, Ok(Err(Fail::Flood(66_000..=66_517)))));
    }

    #[test]
    fn a_late_answer_is_not_a_refusal() {
        let error = |code: i32, text: &str| {
            RpcError::from(tl::types::RpcError {
                error_code: code,
                error_message: text.into(),
            })
        };
        assert!(is_late(&error(-503, "Timeout")));
        for (code, text) in [(500, "RPC_CALL_FAIL"), (400, "FILE_ID_INVALID"), (420, "FLOOD_WAIT_3")] {
            assert!(!is_late(&error(code, text)), "{text}");
        }
    }
}
