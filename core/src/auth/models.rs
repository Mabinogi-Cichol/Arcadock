use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPreferences {
    pub theme: Theme,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRecord {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    #[serde(default)]
    pub disabled: bool,
    pub password_hash: String,
    pub library_access: LibraryAccess,
    #[serde(default)]
    pub preferences: UserPreferences,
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
    pub preferences: UserPreferences,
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
            preferences: user.preferences.clone(),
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
    pub preferences: UserPreferences,
    pub created_at: String,
    pub updated_at: String,
    pub active_session_count: usize,
}

impl AdminUserDto {
    pub(super) fn from_record(user: &UserRecord, active_session_count: usize) -> Self {
        Self {
            id: user.id.clone(),
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            role: user.role,
            disabled: user.disabled,
            library_access: user.library_access.clone(),
            preferences: user.preferences.clone(),
            created_at: user.created_at.clone(),
            updated_at: user.updated_at.clone(),
            active_session_count,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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
