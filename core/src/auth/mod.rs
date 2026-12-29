use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Instant, SystemTime};

use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::db::Db;
use crate::util::{format_utc, system_time_to_epoch_secs};

mod crypto;
mod models;
mod rate_limit;

#[allow(unused_imports)] // Preserve the auth::LibraryAccessMode path.
pub use models::LibraryAccessMode;
pub use models::{
    AdminUserDto, AuthError, AuthenticatedSession, CreateUserInput, IssuedSession, LibraryAccess,
    SessionDto, SessionRecord, Theme, UpdateUserInput, UserDto, UserPreferences, UserRecord,
    UserRole,
};

use crypto::{
    dummy_password_hash, enforce_session_limit, hash_password_blocking, new_session,
    normalize_display_name, parse_rfc3339_utc, random_prefixed_id, sha256_hex, validate_password,
    validate_username, verify_password_blocking,
};
use rate_limit::LoginRateLimiter;

const MAX_SESSIONS_PER_USER: usize = 16;
const TOUCH_THROTTLE_SECS: i128 = 3600;

struct AuthData {
    users: Vec<UserRecord>,
    sessions: Vec<SessionRecord>,
}

pub struct AuthStore {
    db: Db,
    state: Arc<RwLock<AuthData>>,
    write_lock: Arc<Mutex<()>>,
    rate_limiter: LoginRateLimiter,
}

impl AuthStore {
    pub fn load(db: Db) -> Result<Self, AuthError> {
        let users = db
            .list_users()
            .map_err(|error| AuthError::Storage(error.to_string()))?;
        let sessions = db
            .list_sessions()
            .map_err(|error| AuthError::Storage(error.to_string()))?;

        Ok(Self {
            db,
            state: Arc::new(RwLock::new(AuthData { users, sessions })),
            write_lock: Arc::new(Mutex::new(())),
            rate_limiter: LoginRateLimiter::new(),
        })
    }

    pub fn is_initialized(&self) -> bool {
        let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
        !guard.users.is_empty()
    }

    pub async fn update_preferences(
        &self,
        id: &str,
        preferences: UserPreferences,
    ) -> Result<UserDto, AuthError> {
        let write_guard = self.write_lock.clone().lock_owned().await;
        let mut users = self
            .state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .users
            .clone();
        let user = users
            .iter_mut()
            .find(|user| user.id == id)
            .ok_or(AuthError::UserNotFound)?;
        if user.disabled {
            return Err(AuthError::UserDisabled);
        }
        user.preferences = preferences;
        user.updated_at = format_utc(SystemTime::now());
        let updated = UserDto::from(&*user);
        self.persist(write_guard, Some(users), None).await?;
        Ok(updated)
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

        let write_guard = self.write_lock.clone().lock_owned().await;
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
            preferences: UserPreferences::default(),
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

        self.persist(write_guard, Some(users), Some(sessions))
            .await?;
        Ok(issued)
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        remember_me: bool,
        user_agent: &str,
        ip: Option<IpAddr>,
    ) -> Result<IssuedSession, AuthError> {
        let key = (ip, username.trim().to_ascii_lowercase());
        let now_instant = Instant::now();
        if self.rate_limiter.is_locked(&key, now_instant) {
            return Err(AuthError::RateLimited);
        }

        let target = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            guard
                .users
                .iter()
                .find(|user| user.username.eq_ignore_ascii_case(&key.1))
                .cloned()
        };

        let Some(user) = target else {
            let dummy = dummy_password_hash().to_owned();
            let _ = verify_password_blocking(password.to_owned(), dummy).await;
            self.rate_limiter.record_failure(key, Instant::now());
            return Err(AuthError::InvalidCredentials);
        };

        let valid = verify_password_blocking(password.to_owned(), user.password_hash.clone()).await;
        if !valid {
            self.rate_limiter.record_failure(key, Instant::now());
            return Err(AuthError::InvalidCredentials);
        }
        if user.disabled {
            self.rate_limiter.clear(&key);
            return Err(AuthError::UserDisabled);
        }

        self.rate_limiter.clear(&key);

        let write_guard = self.write_lock.clone().lock_owned().await;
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

        self.persist(write_guard, None, Some(sessions)).await?;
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

        let write_guard = self.write_lock.clone().lock_owned().await;
        let index = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            let index = guard
                .sessions
                .iter()
                .position(|s| s.token_hash == token_hash)?;
            let session = &guard.sessions[index];
            guard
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
            index
        };

        let db = self.db.clone();
        let state = self.state.clone();
        let now_str = format_utc(now);
        let id = session_id.clone();
        let refresh_cookie = match tokio::task::spawn_blocking(move || {
            let _guard = write_guard;
            let updated = db.update_session_last_used(&id, &now_str)?;
            if updated {
                state
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .sessions[index]
                    .last_used_at = now_str;
            }
            Ok::<_, crate::db::DbError>(updated)
        })
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))
        .and_then(|result| result.map_err(|error| AuthError::Storage(error.to_string())))
        {
            Ok(updated) => updated,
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
        let write_guard = self.write_lock.clone().lock_owned().await;
        let mut sessions = {
            let guard = self.state.read().unwrap_or_else(PoisonError::into_inner);
            if !guard.sessions.iter().any(|s| s.token_hash == token_hash) {
                return Ok(());
            }
            guard.sessions.clone()
        };
        sessions.retain(|s| s.token_hash != token_hash);
        self.persist(write_guard, None, Some(sessions)).await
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

        let write_guard = self.write_lock.clone().lock_owned().await;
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
        sessions.retain(|s| s.user_id != user_id || s.id == current_session_id);
        self.persist(write_guard, Some(users), Some(sessions)).await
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
        let write_guard = self.write_lock.clone().lock_owned().await;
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
        self.persist(write_guard, None, Some(sessions)).await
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

        let write_guard = self.write_lock.clone().lock_owned().await;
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
            preferences: UserPreferences::default(),
            created_at: now.clone(),
            updated_at: now,
        };
        let dto = AdminUserDto::from_record(&user, 0);
        users.push(user);

        self.persist(write_guard, Some(users), None).await?;
        Ok(dto)
    }

    pub async fn update_user(
        &self,
        actor_user_id: Option<&str>,
        target_user_id: &str,
        input: UpdateUserInput,
    ) -> Result<AdminUserDto, AuthError> {
        let write_guard = self.write_lock.clone().lock_owned().await;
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

        if revoke_sessions {
            sessions.retain(|s| s.user_id != target_user_id);
        }

        let active_session_count = sessions
            .iter()
            .filter(|s| s.user_id == target_user_id)
            .count();
        let dto = AdminUserDto::from_record(&users[index], active_session_count);
        self.persist(write_guard, Some(users), Some(sessions))
            .await?;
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

        let write_guard = self.write_lock.clone().lock_owned().await;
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
        let keep_session_id = if actor_user_id == Some(target_user_id) {
            current_session_id
        } else {
            None
        };
        sessions.retain(|s| s.user_id != target_user_id || keep_session_id == Some(s.id.as_str()));
        self.persist(write_guard, Some(users), Some(sessions)).await
    }

    pub async fn delete_user(
        &self,
        actor_user_id: Option<&str>,
        target_user_id: &str,
    ) -> Result<(), AuthError> {
        let write_guard = self.write_lock.clone().lock_owned().await;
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
        sessions.retain(|s| s.user_id != target_user_id);
        self.persist(write_guard, Some(users), Some(sessions)).await
    }

    async fn persist(
        &self,
        write_guard: OwnedMutexGuard<()>,
        users: Option<Vec<UserRecord>>,
        sessions: Option<Vec<SessionRecord>>,
    ) -> Result<(), AuthError> {
        let db = self.db.clone();
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = write_guard;
            {
                let current = state.read().unwrap_or_else(PoisonError::into_inner);
                db.save_auth(
                    users
                        .as_deref()
                        .map(|next| (current.users.as_slice(), next)),
                    sessions
                        .as_deref()
                        .map(|next| (current.sessions.as_slice(), next)),
                )
                .map_err(|error| AuthError::Storage(error.to_string()))?;
            }
            let mut current = state.write().unwrap_or_else(PoisonError::into_inner);
            if let Some(users) = users {
                current.users = users;
            }
            if let Some(sessions) = sessions {
                current.sessions = sessions;
            }
            Ok(())
        })
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?
    }
}

fn count_enabled_admins(users: &[UserRecord]) -> usize {
    users
        .iter()
        .filter(|user| user.role == UserRole::Admin && !user.disabled)
        .count()
}

#[cfg(test)]
mod tests;
