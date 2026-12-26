use super::{admin_plugins::PLUGIN_NOT_FOUND, json_response};

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::auth::AuthError;
use crate::db::DbError;
use crate::distribution::DistributionError;
use crate::plugin::SettingsError;

#[derive(Debug)]
pub(crate) enum ApiError {
    NotFound(&'static str),
    BadQuery,
    BadRequest(&'static str),
    Conflict(&'static str),
    ScrapeFailed,
    InvalidScraperConfig(String),
    Internal,
    Unauthorized,
    Forbidden,
    CsrfRejected,
    SetupRequired,
    InvalidUsername,
    InvalidPassword,
    InvalidCredentials,
    UserDisabled,
    UserNotFound,
    AlreadyInitialized,
    UsernameExists,
    LastAdminForbidden,
    SelfOperationForbidden,
    RateLimited,
    AuthStoreFailed,
    InvalidLibrary,
    InvalidScanConfig(String),
    LastLibraryForbidden,
    DirNotFound,
    ConfigReadOnly,
    LibraryExists,
    ConfigSaveFailed,
    InvalidMeta,
    InvalidImage,
    PayloadTooLarge,
}

impl From<DistributionError> for ApiError {
    fn from(error: DistributionError) -> Self {
        match error {
            DistributionError::AssetNotFound => ASSET_NOT_FOUND,
            DistributionError::DirectoryNotFound => DIRECTORY_NOT_FOUND,
            DistributionError::FileNotFound => Self::NotFound("game file not found"),
            DistributionError::Internal => Self::Internal,
        }
    }
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        tracing::error!(%error, "database operation failed");
        Self::Internal
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::InvalidUsername => Self::InvalidUsername,
            AuthError::InvalidPassword => Self::InvalidPassword,
            AuthError::InvalidCredentials => Self::InvalidCredentials,
            AuthError::UserDisabled => Self::UserDisabled,
            AuthError::UserNotFound => Self::UserNotFound,
            AuthError::SessionNotFound => Self::NotFound("session not found"),
            AuthError::AlreadyInitialized => Self::AlreadyInitialized,
            AuthError::UsernameExists => Self::UsernameExists,
            AuthError::LastAdminForbidden => Self::LastAdminForbidden,
            AuthError::SelfOperationForbidden => Self::SelfOperationForbidden,
            AuthError::RateLimited => Self::RateLimited,
            AuthError::Storage(message) => {
                tracing::error!(%message, "auth store operation failed");
                Self::AuthStoreFailed
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound(message) => (StatusCode::NOT_FOUND, "NOT_FOUND", message),
            Self::BadQuery => (
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST",
                "invalid games query",
            ),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "BAD_REQUEST", message),
            Self::Conflict(message) => (StatusCode::CONFLICT, "CONFLICT", message),
            Self::ScrapeFailed => (
                StatusCode::BAD_GATEWAY,
                "SCRAPE_FAILED",
                "plugin operation failed",
            ),
            Self::InvalidScraperConfig(ref message) => (
                StatusCode::BAD_REQUEST,
                "INVALID_SCRAPER_CONFIG",
                message.as_str(),
            ),
            Self::InvalidScanConfig(ref message) => (
                StatusCode::BAD_REQUEST,
                "INVALID_SCAN_CONFIG",
                message.as_str(),
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "internal server error",
            ),
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "authentication is required",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "admin privileges are required",
            ),
            Self::CsrfRejected => (
                StatusCode::FORBIDDEN,
                "CSRF_REJECTED",
                "cross-site request rejected",
            ),
            Self::SetupRequired => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SETUP_REQUIRED",
                "initial admin setup is required",
            ),
            Self::InvalidUsername => (
                StatusCode::BAD_REQUEST,
                "INVALID_USERNAME",
                "invalid username format",
            ),
            Self::InvalidPassword => (
                StatusCode::BAD_REQUEST,
                "INVALID_PASSWORD",
                "invalid password",
            ),
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "INVALID_CREDENTIALS",
                "invalid username or password",
            ),
            Self::UserDisabled => (
                StatusCode::FORBIDDEN,
                "USER_DISABLED",
                "user account is disabled",
            ),
            Self::UserNotFound => (StatusCode::NOT_FOUND, "USER_NOT_FOUND", "user not found"),
            Self::AlreadyInitialized => (
                StatusCode::CONFLICT,
                "ALREADY_INITIALIZED",
                "instance is already initialized",
            ),
            Self::UsernameExists => (
                StatusCode::CONFLICT,
                "USERNAME_EXISTS",
                "username already exists",
            ),
            Self::LastAdminForbidden => (
                StatusCode::BAD_REQUEST,
                "LAST_ADMIN_FORBIDDEN",
                "at least one enabled admin is required",
            ),
            Self::SelfOperationForbidden => (
                StatusCode::BAD_REQUEST,
                "SELF_OPERATION_FORBIDDEN",
                "cannot disable or delete the current admin account",
            ),
            Self::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "too many failed login attempts",
            ),
            Self::AuthStoreFailed => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "AUTH_STORE_FAILED",
                "failed to persist authentication state",
            ),
            Self::InvalidLibrary => (
                StatusCode::BAD_REQUEST,
                "INVALID_LIBRARY",
                "invalid library ID, name or paths",
            ),
            Self::LastLibraryForbidden => (
                StatusCode::BAD_REQUEST,
                "LAST_LIBRARY_FORBIDDEN",
                "at least one library is required",
            ),
            Self::DirNotFound => (
                StatusCode::NOT_FOUND,
                "DIR_NOT_FOUND",
                "directory not found",
            ),
            Self::ConfigReadOnly => (
                StatusCode::CONFLICT,
                "CONFIG_READONLY",
                "library configuration is read-only",
            ),
            Self::LibraryExists => (
                StatusCode::CONFLICT,
                "LIBRARY_EXISTS",
                "library ID already exists",
            ),
            Self::ConfigSaveFailed => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "CONFIG_SAVE_FAILED",
                "could not save library configuration",
            ),
            Self::InvalidMeta => (
                StatusCode::BAD_REQUEST,
                "INVALID_META",
                "invalid game metadata",
            ),
            Self::InvalidImage => (
                StatusCode::BAD_REQUEST,
                "INVALID_IMAGE",
                "expected a PNG, JPEG or WebP image",
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                "image exceeds 10 MiB",
            ),
        };
        let mut response = json_response(json!({"error": {"code": code, "message": message}}));
        *response.status_mut() = status;
        if matches!(self, Self::Unauthorized) {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"arcadock\""),
            );
        }
        response
    }
}

impl From<SettingsError> for ApiError {
    fn from(error: SettingsError) -> Self {
        match error {
            SettingsError::UnknownPlugin => PLUGIN_NOT_FOUND,
            SettingsError::Invalid => Self::BadRequest("invalid plugin settings"),
            SettingsError::Save => Self::Internal,
        }
    }
}

pub(super) const GAME_NOT_FOUND: ApiError = ApiError::NotFound("game not found");
pub(crate) const ASSET_NOT_FOUND: ApiError = ApiError::NotFound("asset not found");
pub(crate) const DIRECTORY_NOT_FOUND: ApiError = ApiError::NotFound("game directory not found");
