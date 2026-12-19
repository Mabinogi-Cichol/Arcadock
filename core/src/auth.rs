use std::collections::{BTreeSet, HashMap};
use std::error::Error;
use std::fmt::{self, Write as _};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

const SCHEMA_VERSION: u32 = 1;
const USERS_FILE: &str = "users.json";
const SESSIONS_FILE: &str = "sessions.json";
const MAX_SESSIONS_PER_USER: usize = 16;
const TOUCH_THROTTLE_SECS: i128 = 3600;
const MAX_USER_AGENT_CHARS: usize = 256;

const LOGIN_WINDOW: Duration = Duration::from_secs(5 * 60);
const LOGIN_MAX_FAILURES: usize = 10;
const LOGIN_LOCKOUT: Duration = Duration::from_secs(60);
const LOGIN_MAX_ENTRIES: usize = 1024;

const ARGON2_M_COST: u32 = 19_456;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static DUMMY_HASH: OnceLock<String> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryAccessMode {
    All,
    Selected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryAccess {
    pub mode: LibraryAccessMode,
    #[serde(default)]
    pub library_ids: Vec<String>,
}

impl LibraryAccess {
    pub fn all() -> Self {
        Self {
            mode: LibraryAccessMode::All,
            library_ids: Vec::new(),
        }
    }

    pub fn allows(&self, library_id: &str) -> bool {
        match self.mode {
            LibraryAccessMode::All => true,
            LibraryAccessMode::Selected => self.library_ids.iter().any(|id| id == library_id),
        }
    }

    pub fn normalized(&self) -> Self {
        match self.mode {
            LibraryAccessMode::All => Self::all(),
            LibraryAccessMode::Selected => {
                let unique: BTreeSet<String> = self
                    .library_ids
                    .iter()
                    .map(|id| id.trim())
                    .filter(|id| !id.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                Self {
                    mode: LibraryAccessMode::Selected,
                    library_ids: unique.into_iter().collect(),
                }
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct UserRecord {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    #[serde(default)]
    pub disabled: bool,
    pub password_hash: String,
    pub library_access: LibraryAccess,
    pub created_at: String,
    pub updated_at: String,
}

impl fmt::Debug for UserRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserRecord")
            .field("id", &self.id)
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("disabled", &self.disabled)
            .field("password_hash", &"[REDACTED]")
            .field("library_access", &self.library_access)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    pub disabled: bool,
    pub library_access: LibraryAccess,
    pub created_at: String,
    pub updated_at: String,
}

impl From<&UserRecord> for UserDto {
    fn from(user: &UserRecord) -> Self {
        Self {
            id: user.id.clone(),
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role,
            disabled: user.disabled,
            library_access: user.library_access.clone(),
            created_at: user.created_at.clone(),
            updated_at: user.updated_at.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdminUserDto {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    pub disabled: bool,
    pub library_access: LibraryAccess,
    pub created_at: String,
    pub updated_at: String,
    pub active_session_count: usize,
}

impl AdminUserDto {
    fn from_record(user: &UserRecord, active_session_count: usize) -> Self {
        Self {
            id: user.id.clone(),
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role,
            disabled: user.disabled,
            library_access: user.library_access.clone(),
            created_at: user.created_at.clone(),
            updated_at: user.updated_at.clone(),
            active_session_count,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub token_hash: String,
    pub user_id: String,
    #[serde(default)]
    pub remember_me: bool,
    #[serde(default)]
    pub user_agent: String,
    pub created_at: String,
    pub last_used_at: String,
}

impl fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRecord")
            .field("id", &self.id)
            .field("token_hash", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("remember_me", &self.remember_me)
            .field("user_agent", &self.user_agent)
            .field("created_at", &self.created_at)
            .field("last_used_at", &self.last_used_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionDto {
    pub id: String,
    pub user_agent: String,
    pub remember_me: bool,
    pub created_at: String,
    pub last_used_at: String,
    pub current: bool,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedSession {
    pub user: UserDto,
    pub session_id: String,
    pub remember_me: bool,
    pub refresh_cookie: bool,
}

#[derive(Clone)]
pub struct IssuedSession {
    pub user: UserDto,
    pub session_id: String,
    pub raw_token: String,
    pub remember_me: bool,
}

impl fmt::Debug for IssuedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedSession")
            .field("user", &self.user)
            .field("session_id", &self.session_id)
            .field("raw_token", &"[REDACTED]")
            .field("remember_me", &self.remember_me)
            .finish()
    }
}

#[derive(Clone)]
pub struct CreateUserInput {
    pub username: String,
    pub display_name: Option<String>,
    pub password: String,
    pub role: UserRole,
    pub disabled: bool,
    pub library_access: LibraryAccess,
}

#[derive(Clone)]
pub struct UpdateUserInput {
    pub display_name: Option<String>,
    pub role: UserRole,
    pub disabled: bool,
    pub library_access: LibraryAccess,
}

#[derive(Debug)]
pub enum AuthError {
    InvalidUsername,
    InvalidPassword,
    InvalidCredentials,
    UserDisabled,
    UserNotFound,
    SessionNotFound,
    AlreadyInitialized,
    UsernameExists,
    LastAdminForbidden,
    SelfOperationForbidden,
    RateLimited,
    Storage(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUsername => write!(f, "invalid username"),
            Self::InvalidPassword => write!(f, "invalid password"),
            Self::InvalidCredentials => write!(f, "invalid username or password"),
            Self::UserDisabled => write!(f, "user account is disabled"),
            Self::UserNotFound => write!(f, "user not found"),
            Self::SessionNotFound => write!(f, "session not found"),
            Self::AlreadyInitialized => write!(f, "instance is already initialized"),
            Self::UsernameExists => write!(f, "username already exists"),
            Self::LastAdminForbidden => write!(f, "at least one enabled admin is required"),
            Self::SelfOperationForbidden => {
                write!(f, "cannot disable or delete the current admin account")
            }
            Self::RateLimited => write!(f, "too many failed login attempts"),
            Self::Storage(message) => write!(f, "{message}"),
        }
    }
}

impl Error for AuthError {}

#[derive(Serialize, Deserialize)]
struct UsersFile {
    schema_version: u32,
    #[serde(default)]
    users: Vec<UserRecord>,
}

#[derive(Serialize, Deserialize)]
struct SessionsFile {
    schema_version: u32,
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

struct AuthData {
    users: Vec<UserRecord>,
    sessions: Vec<SessionRecord>,
}

struct RateLimitEntry {
    failures: Vec<Instant>,
    locked_until: Option<Instant>,
}

struct LoginRateLimiter {
    entries: StdMutex<HashMap<String, RateLimitEntry>>,
}

impl LoginRateLimiter {
    fn new() -> Self {
        Self {
            entries: StdMutex::new(HashMap::new()),
        }
    }

    fn is_locked(&self, key: &str, now: Instant) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = entries.get_mut(key) else {
            return false;
        };
        if let Some(until) = entry.locked_until {
            if now < until {
                return true;
            }
            entry.locked_until = None;
        }
        entry
            .failures
            .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
        if entry.failures.is_empty() {
            entries.remove(key);
        }
        false
    }

    fn record_failure(&self, key: &str, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if !entries.contains_key(key) && entries.len() >= LOGIN_MAX_ENTRIES {
            entries.retain(|_, entry| {
                let locked = entry.locked_until.is_some_and(|until| now < until);
                entry
                    .failures
                    .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
                locked || !entry.failures.is_empty()
            });
            if entries.len() >= LOGIN_MAX_ENTRIES {
                if let Some(evict_key) = entries
                    .iter()
                    .min_by_key(|(_, entry)| {
                        entry
                            .locked_until
                            .or_else(|| entry.failures.last().copied())
                    })
                    .map(|(k, _)| k.clone())
                {
                    entries.remove(&evict_key);
                }
            }
        }
        let entry = entries
            .entry(key.to_owned())
            .or_insert_with(|| RateLimitEntry {
                failures: Vec::new(),
                locked_until: None,
            });
        entry
            .failures
            .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
        entry.failures.push(now);
        if entry.failures.len() >= LOGIN_MAX_FAILURES {
            entry.locked_until = Some(now + LOGIN_LOCKOUT);
            entry.failures.clear();
        }
    }

    fn clear(&self, key: &str) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(key);
    }
}

pub struct AuthStore {
    auth_dir: PathBuf,
    state: Arc<RwLock<AuthData>>,
    write_lock: Arc<Mutex<()>>,
    rate_limiter: LoginRateLimiter,
}

impl AuthStore {
    pub fn load(data_dir: &Path) -> Result<Self, AuthError> {
        let auth_dir = data_dir.join("auth");
        let users_path = auth_dir.join(USERS_FILE);
        let sessions_path = auth_dir.join(SESSIONS_FILE);

        let users = load_users_file(&users_path)?;
        let mut sessions = load_sessions_file(&sessions_path);
        sessions.retain(|session| {
            users
                .iter()
                .any(|user| user.id == session.user_id && !user.disabled)
        });

        Ok(Self {
            auth_dir,
            state: Arc::new(RwLock::new(AuthData { users, sessions })),
            write_lock: Arc::new(Mutex::new(())),
            rate_limiter: LoginRateLimiter::new(),
        })
    }

    pub fn is_initialized(&self) -> bool {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        !guard.users.is_empty()
    }

    pub async fn setup_first_admin(
        &self,
        username: &str,
        display_name: Option<&str>,
        password: &str,
        user_agent: &str,
    ) -> Result<IssuedSession, AuthError> {
        let username = validate_username(username)?;
        let display_name = normalize_display_name(display_name, &username);
        validate_password(password)?;
        let password_hash = hash_password_blocking(password.to_owned()).await?;

        let _guard = self.write_lock.lock().await;
        let now = format_utc(SystemTime::now());
        let (mut users, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.users.is_empty() {
                return Err(AuthError::AlreadyInitialized);
            }
            (guard.users.clone(), guard.sessions.clone())
        };

        let user = UserRecord {
            id: random_prefixed_id("u_", 16),
            username,
            display_name,
            role: UserRole::Admin,
            disabled: false,
            password_hash,
            library_access: LibraryAccess::all(),
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        let (session, raw_token) = new_session(&user.id, true, user_agent, &now);
        let issued = IssuedSession {
            user: UserDto::from(&user),
            session_id: session.id.clone(),
            raw_token,
            remember_me: true,
        };
        users.push(user);
        sessions.push(session);

        self.write_users(&users)?;
        if let Err(error) = self.write_sessions(&sessions) {
            tracing::warn!(%error, "could not persist initial session after creating admin");
            sessions.clear();
        }
        {
            let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
            guard.users = users;
            guard.sessions = sessions;
        }
        Ok(issued)
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        remember_me: bool,
        user_agent: &str,
    ) -> Result<IssuedSession, AuthError> {
        let key = username.trim().to_ascii_lowercase();
        let now_instant = Instant::now();
        if self.rate_limiter.is_locked(&key, now_instant) {
            return Err(AuthError::RateLimited);
        }

        let target = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            guard
                .users
                .iter()
                .find(|user| user.username.eq_ignore_ascii_case(&key))
                .cloned()
        };

        let Some(user) = target else {
            let dummy = dummy_password_hash().to_owned();
            let _ = verify_password_blocking(password.to_owned(), dummy).await;
            self.rate_limiter.record_failure(&key, Instant::now());
            return Err(AuthError::InvalidCredentials);
        };

        let valid = verify_password_blocking(password.to_owned(), user.password_hash.clone()).await;
        if !valid {
            self.rate_limiter.record_failure(&key, Instant::now());
            return Err(AuthError::InvalidCredentials);
        }
        if user.disabled {
            self.rate_limiter.clear(&key);
            return Err(AuthError::UserDisabled);
        }

        self.rate_limiter.clear(&key);

        let _guard = self.write_lock.lock().await;
        let now = format_utc(SystemTime::now());
        let (latest_user, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            let latest = guard
                .users
                .iter()
                .find(|item| item.id == user.id)
                .cloned()
                .ok_or(AuthError::InvalidCredentials)?;
            if latest.disabled {
                return Err(AuthError::UserDisabled);
            }
            (latest, guard.sessions.clone())
        };

        let (session, raw_token) = new_session(&latest_user.id, remember_me, user_agent, &now);
        let issued = IssuedSession {
            user: UserDto::from(&latest_user),
            session_id: session.id.clone(),
            raw_token,
            remember_me,
        };
        sessions.push(session);
        enforce_session_limit(&mut sessions, &latest_user.id, MAX_SESSIONS_PER_USER);

        self.write_sessions(&sessions)?;
        {
            let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
            guard.sessions = sessions;
        }
        Ok(issued)
    }

    pub async fn authenticate_token(&self, raw_token: &str) -> Option<AuthenticatedSession> {
        self.authenticate_token_at(raw_token, SystemTime::now())
            .await
    }

    async fn authenticate_token_at(
        &self,
        raw_token: &str,
        now: SystemTime,
    ) -> Option<AuthenticatedSession> {
        if raw_token.is_empty() {
            return None;
        }
        let token_hash = sha256_hex(raw_token.as_bytes());
        let now_secs = system_time_to_epoch_secs(now);

        let (user, session_id, remember_me, needs_touch) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            let session = guard.sessions.iter().find(|s| s.token_hash == token_hash)?;
            let user = guard
                .users
                .iter()
                .find(|u| u.id == session.user_id && !u.disabled)?;
            let last_secs = parse_rfc3339_utc(&session.last_used_at).unwrap_or(0);
            let needs_touch = now_secs - last_secs > TOUCH_THROTTLE_SECS;
            (
                UserDto::from(user),
                session.id.clone(),
                session.remember_me,
                needs_touch,
            )
        };

        if !needs_touch {
            return Some(AuthenticatedSession {
                user,
                session_id,
                remember_me,
                refresh_cookie: false,
            });
        }

        let _guard = self.write_lock.lock().await;
        let mut sessions = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            let session = guard.sessions.iter().find(|s| s.token_hash == token_hash)?;
            let _user = guard
                .users
                .iter()
                .find(|u| u.id == session.user_id && !u.disabled)?;
            let last_secs = parse_rfc3339_utc(&session.last_used_at).unwrap_or(0);
            if now_secs - last_secs <= TOUCH_THROTTLE_SECS {
                return Some(AuthenticatedSession {
                    user,
                    session_id,
                    remember_me,
                    refresh_cookie: false,
                });
            }
            guard.sessions.clone()
        };

        let now_str = format_utc(now);
        if let Some(session) = sessions.iter_mut().find(|s| s.token_hash == token_hash) {
            session.last_used_at = now_str;
        }
        let refresh_cookie = match self.write_sessions(&sessions) {
            Ok(()) => {
                let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
                guard.sessions = sessions;
                true
            }
            Err(error) => {
                tracing::warn!(%error, "could not update session last_used_at");
                false
            }
        };

        Some(AuthenticatedSession {
            user,
            session_id,
            remember_me,
            refresh_cookie,
        })
    }

    pub async fn logout_token(&self, raw_token: &str) -> Result<(), AuthError> {
        if raw_token.is_empty() {
            return Ok(());
        }
        let token_hash = sha256_hex(raw_token.as_bytes());
        let _guard = self.write_lock.lock().await;
        let mut sessions = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.sessions.iter().any(|s| s.token_hash == token_hash) {
                return Ok(());
            }
            guard.sessions.clone()
        };
        sessions.retain(|s| s.token_hash != token_hash);
        self.write_sessions(&sessions)?;
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.sessions = sessions;
        Ok(())
    }

    pub async fn change_password(
        &self,
        user_id: &str,
        current_session_id: &str,
        current_password: &str,
        new_password: &str,
    ) -> Result<(), AuthError> {
        validate_password(new_password)?;
        let existing_hash = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            let user = guard
                .users
                .iter()
                .find(|u| u.id == user_id)
                .ok_or(AuthError::UserNotFound)?;
            user.password_hash.clone()
        };
        if !verify_password_blocking(current_password.to_owned(), existing_hash).await {
            return Err(AuthError::InvalidPassword);
        }
        let new_hash = hash_password_blocking(new_password.to_owned()).await?;

        let _guard = self.write_lock.lock().await;
        let (mut users, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.users.iter().any(|u| u.id == user_id) {
                return Err(AuthError::UserNotFound);
            }
            (guard.users.clone(), guard.sessions.clone())
        };
        let now = format_utc(SystemTime::now());
        if let Some(user) = users.iter_mut().find(|u| u.id == user_id) {
            user.password_hash = new_hash;
            user.updated_at = now;
        }
        self.write_users(&users)?;

        let old_len = sessions.len();
        sessions.retain(|s| s.user_id != user_id || s.id == current_session_id);
        if sessions.len() != old_len {
            if let Err(error) = self.write_sessions(&sessions) {
                tracing::warn!(%error, "could not persist session revocation after password change");
            }
        }
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.users = users;
        guard.sessions = sessions;
        Ok(())
    }

    pub fn list_user_sessions(&self, user_id: &str, current_session_id: &str) -> Vec<SessionDto> {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        let mut sessions: Vec<_> = guard
            .sessions
            .iter()
            .filter(|s| s.user_id == user_id)
            .map(|s| SessionDto {
                id: s.id.clone(),
                user_agent: s.user_agent.clone(),
                remember_me: s.remember_me,
                created_at: s.created_at.clone(),
                last_used_at: s.last_used_at.clone(),
                current: s.id == current_session_id,
            })
            .collect();
        sessions.sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
        sessions
    }

    pub async fn revoke_user_session(
        &self,
        user_id: &str,
        session_id: &str,
    ) -> Result<(), AuthError> {
        let _guard = self.write_lock.lock().await;
        let mut sessions = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard
                .sessions
                .iter()
                .any(|s| s.user_id == user_id && s.id == session_id)
            {
                return Err(AuthError::SessionNotFound);
            }
            guard.sessions.clone()
        };
        sessions.retain(|s| !(s.user_id == user_id && s.id == session_id));
        self.write_sessions(&sessions)?;
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.sessions = sessions;
        Ok(())
    }

    pub fn list_users(&self) -> Vec<AdminUserDto> {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for session in &guard.sessions {
            *counts.entry(session.user_id.as_str()).or_insert(0) += 1;
        }
        guard
            .users
            .iter()
            .map(|user| {
                AdminUserDto::from_record(user, counts.get(user.id.as_str()).copied().unwrap_or(0))
            })
            .collect()
    }

    pub async fn create_user(&self, input: CreateUserInput) -> Result<AdminUserDto, AuthError> {
        let username = validate_username(&input.username)?;
        let display_name = normalize_display_name(input.display_name.as_deref(), &username);
        validate_password(&input.password)?;
        let password_hash = hash_password_blocking(input.password).await?;
        let library_access = match input.role {
            UserRole::Admin => LibraryAccess::all(),
            UserRole::User => input.library_access.normalized(),
        };

        let _guard = self.write_lock.lock().await;
        let mut users = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if guard
                .users
                .iter()
                .any(|u| u.username.eq_ignore_ascii_case(&username))
            {
                return Err(AuthError::UsernameExists);
            }
            guard.users.clone()
        };

        let now = format_utc(SystemTime::now());
        let user = UserRecord {
            id: random_prefixed_id("u_", 16),
            username,
            display_name,
            role: input.role,
            disabled: input.disabled,
            password_hash,
            library_access,
            created_at: now.clone(),
            updated_at: now,
        };
        let dto = AdminUserDto::from_record(&user, 0);
        users.push(user);

        self.write_users(&users)?;
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.users = users;
        Ok(dto)
    }

    pub async fn update_user(
        &self,
        actor_user_id: Option<&str>,
        target_user_id: &str,
        input: UpdateUserInput,
    ) -> Result<AdminUserDto, AuthError> {
        let _guard = self.write_lock.lock().await;
        let (mut users, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            (guard.users.clone(), guard.sessions.clone())
        };
        let index = users
            .iter()
            .position(|u| u.id == target_user_id)
            .ok_or(AuthError::UserNotFound)?;

        if actor_user_id == Some(target_user_id) && input.disabled {
            return Err(AuthError::SelfOperationForbidden);
        }

        let was_admin = users[index].role == UserRole::Admin;
        let was_enabled_admin = was_admin && !users[index].disabled;
        let will_be_enabled_admin = input.role == UserRole::Admin && !input.disabled;
        if was_enabled_admin && !will_be_enabled_admin && count_enabled_admins(&users) <= 1 {
            return Err(AuthError::LastAdminForbidden);
        }

        let username = users[index].username.clone();
        let display_name = normalize_display_name(input.display_name.as_deref(), &username);
        let library_access = match input.role {
            UserRole::Admin => LibraryAccess::all(),
            UserRole::User => input.library_access.normalized(),
        };
        let revoke_sessions = input.disabled || (was_admin && input.role == UserRole::User);

        let now = format_utc(SystemTime::now());
        users[index].display_name = display_name;
        users[index].role = input.role;
        users[index].disabled = input.disabled;
        users[index].library_access = library_access;
        users[index].updated_at = now;

        self.write_users(&users)?;

        if revoke_sessions {
            let old_len = sessions.len();
            sessions.retain(|s| s.user_id != target_user_id);
            if sessions.len() != old_len {
                if let Err(error) = self.write_sessions(&sessions) {
                    tracing::warn!(%error, "could not persist session revocation after user update");
                }
            }
        }

        let active_session_count = sessions
            .iter()
            .filter(|s| s.user_id == target_user_id)
            .count();
        let dto = AdminUserDto::from_record(&users[index], active_session_count);
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.users = users;
        guard.sessions = sessions;
        Ok(dto)
    }

    pub async fn reset_user_password(
        &self,
        actor_user_id: Option<&str>,
        target_user_id: &str,
        current_session_id: Option<&str>,
        new_password: &str,
    ) -> Result<(), AuthError> {
        validate_password(new_password)?;
        let new_hash = hash_password_blocking(new_password.to_owned()).await?;

        let _guard = self.write_lock.lock().await;
        let (mut users, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.users.iter().any(|u| u.id == target_user_id) {
                return Err(AuthError::UserNotFound);
            }
            (guard.users.clone(), guard.sessions.clone())
        };
        let now = format_utc(SystemTime::now());
        if let Some(user) = users.iter_mut().find(|u| u.id == target_user_id) {
            user.password_hash = new_hash;
            user.updated_at = now;
        }
        self.write_users(&users)?;

        let keep_session_id = if actor_user_id == Some(target_user_id) {
            current_session_id
        } else {
            None
        };
        let old_len = sessions.len();
        sessions.retain(|s| s.user_id != target_user_id || keep_session_id == Some(s.id.as_str()));
        if sessions.len() != old_len {
            if let Err(error) = self.write_sessions(&sessions) {
                tracing::warn!(%error, "could not persist session revocation after password reset");
            }
        }
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.users = users;
        guard.sessions = sessions;
        Ok(())
    }

    pub async fn delete_user(
        &self,
        actor_user_id: Option<&str>,
        target_user_id: &str,
    ) -> Result<(), AuthError> {
        let _guard = self.write_lock.lock().await;
        let (mut users, mut sessions) = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            (guard.users.clone(), guard.sessions.clone())
        };
        let index = users
            .iter()
            .position(|u| u.id == target_user_id)
            .ok_or(AuthError::UserNotFound)?;

        if actor_user_id == Some(target_user_id) {
            return Err(AuthError::SelfOperationForbidden);
        }
        if users[index].role == UserRole::Admin
            && !users[index].disabled
            && count_enabled_admins(&users) <= 1
        {
            return Err(AuthError::LastAdminForbidden);
        }

        users.remove(index);
        self.write_users(&users)?;

        let old_len = sessions.len();
        sessions.retain(|s| s.user_id != target_user_id);
        if sessions.len() != old_len {
            if let Err(error) = self.write_sessions(&sessions) {
                tracing::warn!(%error, "could not persist session revocation after user deletion");
            }
        }
        let mut guard = self.state.write().unwrap_or_else(PoisonError::into_inner);
        guard.users = users;
        guard.sessions = sessions;
        Ok(())
    }

    fn write_users(&self, users: &[UserRecord]) -> Result<(), AuthError> {
        let file = UsersFile {
            schema_version: SCHEMA_VERSION,
            users: users.to_vec(),
        };
        let content = serde_json::to_vec_pretty(&file)
            .map_err(|error| AuthError::Storage(format!("cannot serialize users.json: {error}")))?;
        atomic_write_private(&self.auth_dir.join(USERS_FILE), &content)
            .map_err(|error| AuthError::Storage(format!("cannot write users.json: {error}")))
    }

    fn write_sessions(&self, sessions: &[SessionRecord]) -> Result<(), AuthError> {
        let file = SessionsFile {
            schema_version: SCHEMA_VERSION,
            sessions: sessions.to_vec(),
        };
        let content = serde_json::to_vec_pretty(&file).map_err(|error| {
            AuthError::Storage(format!("cannot serialize sessions.json: {error}"))
        })?;
        atomic_write_private(&self.auth_dir.join(SESSIONS_FILE), &content)
            .map_err(|error| AuthError::Storage(format!("cannot write sessions.json: {error}")))
    }
}

fn load_users_file(path: &Path) -> Result<Vec<UserRecord>, AuthError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(AuthError::Storage(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    let parsed: UsersFile = serde_json::from_slice(&bytes).map_err(|error| {
        AuthError::Storage(format!("corrupted users file {}: {error}", path.display()))
    })?;
    if parsed.schema_version != SCHEMA_VERSION {
        return Err(AuthError::Storage(format!(
            "unsupported users schema_version {} in {}",
            parsed.schema_version,
            path.display()
        )));
    }
    Ok(parsed.users)
}

fn load_sessions_file(path: &Path) -> Vec<SessionRecord> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "cannot read sessions.json; starting with empty session store"
            );
            return Vec::new();
        }
    };
    match serde_json::from_slice::<SessionsFile>(&bytes) {
        Ok(parsed) if parsed.schema_version == SCHEMA_VERSION => parsed.sessions,
        Ok(parsed) => {
            tracing::warn!(
                path = %path.display(),
                schema_version = parsed.schema_version,
                "unsupported sessions.json schema_version; starting with empty session store"
            );
            Vec::new()
        }
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "corrupted sessions.json; starting with empty session store"
            );
            Vec::new()
        }
    }
}

fn atomic_write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("target path has no parent directory"))?;
    fs::create_dir_all(parent)?;
    set_private_dir_mode(parent)?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("auth");
    let pid = std::process::id();
    let mut attempt = 0u32;
    let (tmp_path, mut file) = loop {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.{pid}.{counter}.tmp"));
        match create_private_file(&candidate) {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    };

    let result = (|| {
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(unix)]
fn set_private_dir_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn set_private_dir_mode(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn validate_username(raw: &str) -> Result<String, AuthError> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if !(2..=32).contains(&bytes.len()) || !bytes[0].is_ascii_alphanumeric() {
        return Err(AuthError::InvalidUsername);
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(AuthError::InvalidUsername);
    }
    Ok(trimmed.to_owned())
}

fn normalize_display_name(raw: Option<&str>, fallback: &str) -> String {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value.chars().take(64).collect(),
        None => fallback.to_owned(),
    }
}

fn validate_password(password: &str) -> Result<(), AuthError> {
    let count = password.chars().count();
    if !(8..=128).contains(&count) {
        return Err(AuthError::InvalidPassword);
    }
    Ok(())
}

fn count_enabled_admins(users: &[UserRecord]) -> usize {
    users
        .iter()
        .filter(|user| user.role == UserRole::Admin && !user.disabled)
        .count()
}

fn new_session(
    user_id: &str,
    remember_me: bool,
    user_agent: &str,
    now: &str,
) -> (SessionRecord, String) {
    let raw_token = random_hex(32);
    let token_hash = sha256_hex(raw_token.as_bytes());
    let session = SessionRecord {
        id: random_prefixed_id("s_", 8),
        token_hash,
        user_id: user_id.to_owned(),
        remember_me,
        user_agent: sanitize_user_agent(user_agent),
        created_at: now.to_owned(),
        last_used_at: now.to_owned(),
    };
    (session, raw_token)
}

fn enforce_session_limit(sessions: &mut Vec<SessionRecord>, user_id: &str, max_per_user: usize) {
    let mut user_indices: Vec<(usize, i128)> = sessions
        .iter()
        .enumerate()
        .filter(|(_, session)| session.user_id == user_id)
        .map(|(index, session)| (index, parse_rfc3339_utc(&session.last_used_at).unwrap_or(0)))
        .collect();
    if user_indices.len() <= max_per_user {
        return;
    }
    user_indices.sort_by_key(|&(index, ts)| (ts, index));
    let remove_count = user_indices.len() - max_per_user;
    let mut to_remove: Vec<usize> = user_indices
        .into_iter()
        .take(remove_count)
        .map(|(index, _)| index)
        .collect();
    to_remove.sort_unstable_by(|a, b| b.cmp(a));
    for index in to_remove {
        sessions.remove(index);
    }
}

fn sanitize_user_agent(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_USER_AGENT_CHARS)
        .collect()
}

fn argon2_instance() -> Argon2<'static> {
    let params = Params::new(ARGON2_M_COST, ARGON2_T_COST, ARGON2_P_COST, None)
        .expect("valid Argon2 params");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn hash_password_sync(password: &str) -> Result<String, AuthError> {
    let mut salt_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|error| AuthError::Storage(format!("salt encoding failed: {error}")))?;
    argon2_instance()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| AuthError::Storage(format!("password hashing failed: {error}")))
}

fn verify_password_sync(password: &str, encoded_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded_hash) else {
        return false;
    };
    argon2_instance()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

async fn hash_password_blocking(password: String) -> Result<String, AuthError> {
    tokio::task::spawn_blocking(move || hash_password_sync(&password))
        .await
        .map_err(|_| AuthError::Storage("password hashing task failed".into()))?
}

async fn verify_password_blocking(password: String, encoded_hash: String) -> bool {
    tokio::task::spawn_blocking(move || verify_password_sync(&password, &encoded_hash))
        .await
        .unwrap_or(false)
}

fn dummy_password_hash() -> &'static str {
    DUMMY_HASH.get_or_init(|| {
        hash_password_sync("arcadock-dummy-timing-guard")
            .expect("dummy Argon2id hash generation succeeds")
    })
}

fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut bytes);
    encode_lower_hex(&bytes)
}

fn random_prefixed_id(prefix: &str, num_bytes: usize) -> String {
    format!("{prefix}{}", random_hex(num_bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_lower_hex(&digest)
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn system_time_to_epoch_secs(time: SystemTime) -> i128 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i128::from(duration.as_secs()),
        Err(error) => {
            let duration = error.duration();
            -i128::from(duration.as_secs()) - i128::from(duration.subsec_nanos() != 0)
        }
    }
}

fn format_utc(time: SystemTime) -> String {
    let seconds = system_time_to_epoch_secs(time);
    let day_seconds = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (day_seconds / 3600, day_seconds / 60 % 60, day_seconds % 60);

    // Use 400-year Gregorian cycles starting in March so leap days end the year.
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = era * 400 + year_of_era + i128::from(month < 3);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn parse_rfc3339_utc(value: &str) -> Option<i128> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' || !value.ends_with('Z') {
        return None;
    }
    let year: i128 = value.get(0..4)?.parse().ok()?;
    let month: i128 = value.get(5..7)?.parse().ok()?;
    let day: i128 = value.get(8..10)?.parse().ok()?;
    let hour: i128 = value.get(11..13)?.parse().ok()?;
    let minute: i128 = value.get(14..16)?.parse().ok()?;
    let second: i128 = value.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let adjusted_year = year - i128::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let march_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * march_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_store() -> (tempfile::TempDir, Arc<AuthStore>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(AuthStore::load(dir.path()).unwrap());
        (dir, store)
    }

    #[tokio::test]
    async fn setup_is_single_shot_even_under_concurrency() {
        let (dir, store) = test_store();
        assert!(!store.is_initialized());
        // Loading an uninitialized store must not eagerly create <data_dir>/auth/.
        assert!(!dir.path().join("auth").exists());

        let s1 = store.clone();
        let s2 = store.clone();
        let (r1, r2) = tokio::join!(
            s1.setup_first_admin("admin", Some("管理员"), "correct-horse-1", "agent-a"),
            s2.setup_first_admin("admin2", Some("备用"), "correct-horse-2", "agent-b"),
        );

        let results = [r1, r2];
        let ok_count = results.iter().filter(|r| r.is_ok()).count();
        let already_count = results
            .iter()
            .filter(|r| matches!(r, Err(AuthError::AlreadyInitialized)))
            .count();
        assert_eq!(ok_count, 1);
        assert_eq!(already_count, 1);
        assert!(store.is_initialized());
        assert!(dir.path().join("auth").join(USERS_FILE).exists());
        assert!(dir.path().join("auth").join(SESSIONS_FILE).exists());
    }

    #[tokio::test]
    async fn argon2id_hash_and_debug_redaction() {
        let (dir, store) = test_store();
        let issued = store
            .setup_first_admin("AdminUser", None, "super-secret-pass-99", "Browser/1.0")
            .await
            .unwrap();

        let users_raw = fs::read_to_string(dir.path().join("auth").join(USERS_FILE)).unwrap();
        assert!(users_raw.contains("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(!users_raw.contains("super-secret-pass-99"));

        let sessions_raw = fs::read_to_string(dir.path().join("auth").join(SESSIONS_FILE)).unwrap();
        assert!(!sessions_raw.contains(&issued.raw_token));
        assert!(sessions_raw.contains(&sha256_hex(issued.raw_token.as_bytes())));
        assert!(!sessions_raw.contains("expires_at"));

        let guard = store.state.read().unwrap();
        let user_dbg = format!("{:?}", guard.users[0]);
        let session_dbg = format!("{:?}", guard.sessions[0]);
        drop(guard);
        let issued_dbg = format!("{issued:?}");

        assert!(!user_dbg.contains("$argon2id$"));
        assert!(user_dbg.contains("[REDACTED]"));
        assert!(!session_dbg.contains(&sha256_hex(issued.raw_token.as_bytes())));
        assert!(session_dbg.contains("[REDACTED]"));
        assert!(!issued_dbg.contains(&issued.raw_token));
        assert!(issued_dbg.contains("[REDACTED]"));
    }

    #[test]
    fn corrupted_users_fails_closed_and_corrupted_sessions_fails_safe() {
        let dir = tempfile::tempdir().unwrap();
        let auth_dir = dir.path().join("auth");
        fs::create_dir_all(&auth_dir).unwrap();

        fs::write(auth_dir.join(USERS_FILE), b"{not-json").unwrap();
        assert!(AuthStore::load(dir.path()).is_err());

        fs::write(
            auth_dir.join(USERS_FILE),
            r#"{"schema_version": 2, "users": []}"#,
        )
        .unwrap();
        assert!(AuthStore::load(dir.path()).is_err());

        fs::write(
            auth_dir.join(USERS_FILE),
            r#"{"schema_version": 1, "users": []}"#,
        )
        .unwrap();
        fs::write(auth_dir.join(SESSIONS_FILE), b"{broken-sessions").unwrap();
        let store = AuthStore::load(dir.path()).unwrap();
        assert!(!store.is_initialized());
        assert!(store.list_users().is_empty());
    }

    #[test]
    fn atomic_write_private_replaces_file_and_leaves_no_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("auth").join(USERS_FILE);
        atomic_write_private(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        atomic_write_private(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
        let entries: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 1);
    }

    #[tokio::test]
    async fn self_lock_protection_and_instant_revocation() {
        let (_dir, store) = test_store();
        let admin = store
            .setup_first_admin("admin", Some("Admin"), "password-1234", "UA")
            .await
            .unwrap();

        // Cannot disable or delete self.
        assert!(matches!(
            store
                .update_user(
                    Some(&admin.user.id),
                    &admin.user.id,
                    UpdateUserInput {
                        display_name: None,
                        role: UserRole::Admin,
                        disabled: true,
                        library_access: LibraryAccess::all(),
                    },
                )
                .await,
            Err(AuthError::SelfOperationForbidden)
        ));
        assert!(matches!(
            store
                .delete_user(Some(&admin.user.id), &admin.user.id)
                .await,
            Err(AuthError::SelfOperationForbidden)
        ));

        // Cannot demote or disable the last enabled admin even via legacy token actor.
        assert!(matches!(
            store
                .update_user(
                    None,
                    &admin.user.id,
                    UpdateUserInput {
                        display_name: None,
                        role: UserRole::User,
                        disabled: false,
                        library_access: LibraryAccess::all(),
                    },
                )
                .await,
            Err(AuthError::LastAdminForbidden)
        ));
        assert!(matches!(
            store.delete_user(None, &admin.user.id).await,
            Err(AuthError::LastAdminForbidden)
        ));

        let user = store
            .create_user(CreateUserInput {
                username: "deck".into(),
                display_name: Some("Steam Deck".into()),
                password: "deck-password-1".into(),
                role: UserRole::User,
                disabled: false,
                library_access: LibraryAccess {
                    mode: LibraryAccessMode::Selected,
                    library_ids: vec!["b".into(), "a".into(), "a".into(), " ".into()],
                },
            })
            .await
            .unwrap();
        assert_eq!(user.library_access.library_ids, vec!["a", "b"]);

        let s1 = store
            .login("DECK", "deck-password-1", true, "Deck-1")
            .await
            .unwrap();
        let s2 = store
            .login("deck", "deck-password-1", false, "Deck-2")
            .await
            .unwrap();
        assert!(store.authenticate_token(&s1.raw_token).await.is_some());
        assert!(store.authenticate_token(&s2.raw_token).await.is_some());

        // Self password change keeps current session and revokes the other.
        store
            .change_password(
                &user.id,
                &s1.session_id,
                "deck-password-1",
                "deck-password-2",
            )
            .await
            .unwrap();
        assert!(store.authenticate_token(&s1.raw_token).await.is_some());
        assert!(store.authenticate_token(&s2.raw_token).await.is_none());

        // Admin reset password revokes target user's sessions.
        store
            .reset_user_password(Some(&admin.user.id), &user.id, None, "deck-password-3")
            .await
            .unwrap();
        assert!(store.authenticate_token(&s1.raw_token).await.is_none());

        // Disabling revokes all sessions and blocks login.
        let s3 = store
            .login("deck", "deck-password-3", true, "Deck-3")
            .await
            .unwrap();
        store
            .update_user(
                Some(&admin.user.id),
                &user.id,
                UpdateUserInput {
                    display_name: None,
                    role: UserRole::User,
                    disabled: true,
                    library_access: user.library_access.clone(),
                },
            )
            .await
            .unwrap();
        assert!(store.authenticate_token(&s3.raw_token).await.is_none());
        assert!(matches!(
            store.login("deck", "deck-password-3", true, "Deck-4").await,
            Err(AuthError::UserDisabled)
        ));
    }

    #[tokio::test]
    async fn enforces_session_cap_of_16_evicting_oldest() {
        let (_dir, store) = test_store();
        let first = store
            .setup_first_admin("admin", None, "admin-password-1", "device-0")
            .await
            .unwrap();
        let mut tokens = vec![first.raw_token];
        for i in 1..=16 {
            let issued = store
                .login("admin", "admin-password-1", true, &format!("device-{i}"))
                .await
                .unwrap();
            tokens.push(issued.raw_token);
        }

        let sessions = store.list_user_sessions(&first.user.id, "");
        assert_eq!(sessions.len(), MAX_SESSIONS_PER_USER);
        assert!(store.authenticate_token(&tokens[0]).await.is_none());
        assert!(store.authenticate_token(&tokens[16]).await.is_some());
    }

    #[tokio::test]
    async fn session_touch_is_throttled_to_one_hour() {
        let (_dir, store) = test_store();
        let issued = store
            .setup_first_admin("admin", None, "admin-password-1", "browser")
            .await
            .unwrap();

        let within = SystemTime::now() + Duration::from_secs(1800);
        let auth_within = store
            .authenticate_token_at(&issued.raw_token, within)
            .await
            .unwrap();
        assert!(!auth_within.refresh_cookie);

        let after = SystemTime::now() + Duration::from_secs(3700);
        let auth_after = store
            .authenticate_token_at(&issued.raw_token, after)
            .await
            .unwrap();
        assert!(auth_after.refresh_cookie);

        let auth_again = store
            .authenticate_token_at(&issued.raw_token, after + Duration::from_secs(60))
            .await
            .unwrap();
        assert!(!auth_again.refresh_cookie);
    }

    #[tokio::test]
    async fn login_rate_limiter_locks_after_10_failures_and_clears_on_success() {
        let (_dir, store) = test_store();
        store
            .setup_first_admin("admin", None, "admin-password-1", "browser")
            .await
            .unwrap();

        for _ in 0..LOGIN_MAX_FAILURES {
            let err = store
                .login("ADMIN", "wrong-password", false, "browser")
                .await
                .unwrap_err();
            assert!(matches!(err, AuthError::InvalidCredentials));
        }
        let locked = store
            .login("admin", "admin-password-1", false, "browser")
            .await
            .unwrap_err();
        assert!(matches!(locked, AuthError::RateLimited));

        // Direct limiter check confirms clearing after success resets window.
        store.rate_limiter.clear("admin");
        assert!(store
            .login("admin", "admin-password-1", false, "browser")
            .await
            .is_ok());
    }

    #[test]
    fn username_and_password_validation_and_rfc3339_roundtrip() {
        assert!(validate_username("a").is_err());
        assert!(validate_username("_abc").is_err());
        assert!(validate_username("ab cd").is_err());
        assert_eq!(
            validate_username("  Admin_01.a-b ").unwrap(),
            "Admin_01.a-b"
        );
        assert!(validate_password("1234567").is_err());
        assert!(validate_password("密码至少八位字符").is_ok());

        let sample = SystemTime::UNIX_EPOCH + Duration::from_secs(1_766_143_205);
        let formatted = format_utc(sample);
        assert_eq!(parse_rfc3339_utc(&formatted), Some(1_766_143_205));
    }
}
