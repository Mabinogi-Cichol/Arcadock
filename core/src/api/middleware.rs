use super::{
    auth::{build_session_cookie, is_https_request},
    ApiError, AppState,
};

use std::collections::BTreeSet;
use std::fmt;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method};
use axum::middleware::Next;
use axum::response::Response;
use sha2::{Digest, Sha256};

use crate::auth::{UserDto, UserRole};

use crate::util::hex_encode;

pub(super) const SESSION_COOKIE_NAME: &str = "arcadock_session";

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Principal {
    User {
        user: UserDto,
        session_id: String,
        #[allow(dead_code)]
        raw_token: String,
        #[allow(dead_code)]
        remember_me: bool,
    },
    LegacyAdminToken,
}

impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User {
                user,
                session_id,
                raw_token: _,
                remember_me,
            } => f
                .debug_struct("Principal::User")
                .field("user", user)
                .field("session_id", session_id)
                .field("raw_token", &"[REDACTED]")
                .field("remember_me", remember_me)
                .finish(),
            Self::LegacyAdminToken => write!(f, "Principal::LegacyAdminToken"),
        }
    }
}

impl Principal {
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::LegacyAdminToken)
            || matches!(self, Self::User { user, .. } if user.role == UserRole::Admin)
    }

    pub fn can_access_library(&self, library_id: &str) -> bool {
        match self {
            Self::LegacyAdminToken => true,
            Self::User { user, .. } => {
                user.role == UserRole::Admin || user.library_access.allows(library_id)
            }
        }
    }

    pub fn actor_user_id(&self) -> Option<&str> {
        match self {
            Self::User { user, .. } => Some(&user.id),
            Self::LegacyAdminToken => None,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            Self::User { session_id, .. } => Some(session_id),
            Self::LegacyAdminToken => None,
        }
    }

    /// Generates a deterministic visibility fingerprint for ETag scoping so
    /// switching accounts or changing library permissions invalidates 304 caches.
    pub fn visibility_fingerprint(&self, all_library_ids: &[String]) -> String {
        if self.is_admin() {
            return "all".to_owned();
        }
        let visible: BTreeSet<&str> = all_library_ids
            .iter()
            .map(String::as_str)
            .filter(|id| self.can_access_library(id))
            .collect();
        let mut hasher = Sha256::new();
        hasher.update(b"selected\0");
        for id in visible {
            hasher.update(id.as_bytes());
            hasher.update(b"\n");
        }
        format!("sel:{}", hex_encode(&hasher.finalize()))
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty())
}

pub(super) fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((name, val)) = pair.trim().split_once('=') else {
                continue;
            };
            if name.trim() == SESSION_COOKIE_NAME {
                let token = val.trim();
                if !token.is_empty() {
                    return Some(token.to_owned());
                }
            }
        }
    }
    None
}

fn origin_host_port(origin: &str) -> Option<&str> {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    if scheme.eq_ignore_ascii_case("http") {
        Some(authority.strip_suffix(":80").unwrap_or(authority))
    } else if scheme.eq_ignore_ascii_case("https") {
        Some(authority.strip_suffix(":443").unwrap_or(authority))
    } else {
        Some(authority)
    }
}

fn header_host_matches(origin_authority: &str, headers: &HeaderMap) -> bool {
    let host_match = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .is_some_and(|host| host.eq_ignore_ascii_case(origin_authority));
    if host_match {
        return true;
    }
    headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .is_some_and(|host| host.eq_ignore_ascii_case(origin_authority))
}

pub(super) async fn csrf_protect(request: Request, next: Next) -> Result<Response, ApiError> {
    let is_write = matches!(
        *request.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !is_write || extract_bearer_token(request.headers()).is_some() {
        return Ok(next.run(request).await);
    }

    let headers = request.headers();
    if let Some(origin_value) = headers.get(header::ORIGIN) {
        let origin = origin_value.to_str().map_err(|_| ApiError::CsrfRejected)?;
        let authority = origin_host_port(origin).ok_or(ApiError::CsrfRejected)?;
        if !header_host_matches(authority, headers) {
            return Err(ApiError::CsrfRejected);
        }
    } else if let Some(sec_fetch_site) = headers.get("sec-fetch-site") {
        let value = sec_fetch_site
            .to_str()
            .map_err(|_| ApiError::CsrfRejected)?;
        if value.trim().eq_ignore_ascii_case("cross-site") {
            return Err(ApiError::CsrfRejected);
        }
    }

    Ok(next.run(request).await)
}

pub(super) async fn require_auth(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let secure = is_https_request(request.headers(), request.uri().scheme_str());
    if let Some(raw_token) = extract_session_cookie(request.headers()) {
        if let Some(session) = state.auth.authenticate_token(&raw_token).await {
            let should_refresh = session.refresh_cookie && session.remember_me;
            let refresh_token = should_refresh.then(|| raw_token.clone());
            request.extensions_mut().insert(Principal::User {
                user: session.user,
                session_id: session.session_id,
                raw_token,
                remember_me: session.remember_me,
            });
            let mut response = next.run(request).await;
            if let Some(token) = refresh_token {
                response.headers_mut().append(
                    header::SET_COOKIE,
                    build_session_cookie(&token, true, secure),
                );
            }
            return Ok(response);
        }
    } else if let (Some(expected), Some(token)) =
        (state.admin_digest, extract_bearer_token(request.headers()))
    {
        let actual = Sha256::digest(token);
        // Accumulate differences over the entire fixed-size digest.
        let mut difference = 0;
        for (left, right) in expected.into_iter().zip(actual) {
            difference = std::hint::black_box(difference | (left ^ right));
        }
        if difference == 0 {
            request.extensions_mut().insert(Principal::LegacyAdminToken);
            return Ok(next.run(request).await);
        }
    }

    if !state.auth.is_initialized() {
        Err(ApiError::SetupRequired)
    } else {
        Err(ApiError::Unauthorized)
    }
}

pub(super) async fn require_admin(request: Request, next: Next) -> Result<Response, ApiError> {
    let principal = request
        .extensions()
        .get::<Principal>()
        .ok_or(ApiError::Unauthorized)?;
    if !principal.is_admin() {
        return Err(ApiError::Forbidden);
    }
    Ok(next.run(request).await)
}
