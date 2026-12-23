use super::{
    json_response,
    middleware::{extract_session_cookie, Principal, SESSION_COOKIE_NAME},
    ApiError, AppState,
};

use std::net::SocketAddr;

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{ConnectInfo, Extension, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::auth::{LibraryAccess, Theme, UserDto, UserPreferences, UserRole};

const REMEMBER_ME_MAX_AGE_SECS: u64 = 34_560_000;

pub(super) fn is_https_request(headers: &HeaderMap, uri_scheme: Option<&str>) -> bool {
    if let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
    {
        if proto.eq_ignore_ascii_case("https") {
            return true;
        }
    }
    uri_scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
}

pub(super) fn build_session_cookie(
    raw_token: &str,
    remember_me: bool,
    secure: bool,
) -> HeaderValue {
    let mut cookie = format!("{SESSION_COOKIE_NAME}={raw_token}; HttpOnly; Path=/; SameSite=Lax");
    if remember_me {
        cookie.push_str(&format!("; Max-Age={REMEMBER_ME_MAX_AGE_SECS}"));
    }
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie)
        .expect("session cookie contains only valid ASCII header characters")
}

fn build_clear_session_cookie(secure: bool) -> HeaderValue {
    HeaderValue::from_static(if secure {
        "arcadock_session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0; Secure"
    } else {
        "arcadock_session=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0"
    })
}

fn request_user_agent(headers: &HeaderMap) -> &str {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

pub(super) async fn auth_status(State(state): State<AppState>, request: Request) -> Response {
    let initialized = state.auth.is_initialized();
    let secure = is_https_request(request.headers(), request.uri().scheme_str());
    let mut refresh_cookie = None;
    let user = if let Some(raw_token) = extract_session_cookie(request.headers()) {
        if let Some(session) = state.auth.authenticate_token(&raw_token).await {
            if session.refresh_cookie && session.remember_me {
                refresh_cookie = Some(build_session_cookie(&raw_token, true, secure));
            }
            Some(session.user)
        } else {
            None
        }
    } else {
        None
    };

    let mut response = json_response(json!({
        "initialized": initialized,
        "authenticated": user.is_some(),
        "user": user,
    }));
    if let Some(cookie) = refresh_cookie {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

#[derive(Deserialize)]
pub(super) struct SetupRequest {
    username: String,
    display_name: Option<String>,
    password: String,
}

pub(super) async fn auth_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SetupRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid setup payload"))?;
    let secure = is_https_request(&headers, None);
    let issued = state
        .auth
        .setup_first_admin(
            &payload.username,
            payload.display_name.as_deref(),
            &payload.password,
            request_user_agent(&headers),
        )
        .await?;
    let mut response = json_response(json!({ "user": issued.user }));
    *response.status_mut() = StatusCode::CREATED;
    response.headers_mut().append(
        header::SET_COOKIE,
        build_session_cookie(&issued.raw_token, issued.remember_me, secure),
    );
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct LoginRequest {
    username: String,
    password: String,
    #[serde(default)]
    remember_me: bool,
}

pub(super) async fn auth_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    payload: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid login payload"))?;
    let secure = is_https_request(&headers, None);
    let issued = state
        .auth
        .login(
            &payload.username,
            &payload.password,
            payload.remember_me,
            request_user_agent(&headers),
            peer.map(|Extension(ConnectInfo(addr))| addr.ip().to_canonical()),
        )
        .await?;
    let mut response = json_response(json!({ "user": issued.user }));
    response.headers_mut().append(
        header::SET_COOKIE,
        build_session_cookie(&issued.raw_token, issued.remember_me, secure),
    );
    Ok(response)
}

pub(super) async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let secure = is_https_request(&headers, None);
    if let Some(raw_token) = extract_session_cookie(&headers) {
        if let Err(error) = state.auth.logout_token(&raw_token).await {
            tracing::warn!(%error, "could not remove session during logout");
        }
    }
    let mut response = json_response(json!({ "ok": true }));
    response
        .headers_mut()
        .append(header::SET_COOKIE, build_clear_session_cookie(secure));
    response
}

pub(super) async fn auth_me(Extension(principal): Extension<Principal>) -> Response {
    let user = match principal {
        Principal::User { user, .. } => user,
        Principal::LegacyAdminToken => UserDto {
            id: "legacy_admin_token".to_owned(),
            username: "admin_token".to_owned(),
            display_name: "Legacy Admin Token".to_owned(),
            role: UserRole::Admin,
            disabled: false,
            library_access: LibraryAccess::all(),
            preferences: UserPreferences::default(),
            created_at: String::new(),
            updated_at: String::new(),
        },
    };
    json_response(json!({ "user": user }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PreferencesRequest {
    theme: Theme,
}

pub(super) async fn auth_update_preferences(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    payload: Result<Json<PreferencesRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let user_id = principal.actor_user_id().ok_or(ApiError::Unauthorized)?;
    let Json(request) = payload.map_err(|_| ApiError::BadRequest("invalid preferences payload"))?;
    let user = state
        .auth
        .update_preferences(
            user_id,
            UserPreferences {
                theme: request.theme,
            },
        )
        .await?;
    Ok(json_response(json!({ "user": user })))
}

#[derive(Deserialize)]
pub(super) struct ChangePasswordRequest {
    current_password: String,
    new_password: String,
}

pub(super) async fn auth_change_password(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    payload: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Principal::User {
        user, session_id, ..
    } = principal
    else {
        return Err(ApiError::BadRequest(
            "password change requires a local user session",
        ));
    };
    let Json(payload) =
        payload.map_err(|_| ApiError::BadRequest("invalid password change payload"))?;
    state
        .auth
        .change_password(
            &user.id,
            &session_id,
            &payload.current_password,
            &payload.new_password,
        )
        .await?;
    Ok(json_response(json!({ "ok": true })))
}

pub(super) async fn auth_list_sessions(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
) -> Result<Response, ApiError> {
    let Principal::User {
        user, session_id, ..
    } = principal
    else {
        return Err(ApiError::BadRequest(
            "session listing requires a local user session",
        ));
    };
    let sessions = state.auth.list_user_sessions(&user.id, &session_id);
    Ok(json_response(json!({ "sessions": sessions })))
}

pub(super) async fn auth_revoke_session(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Principal::User { user, .. } = principal else {
        return Err(ApiError::BadRequest(
            "session revocation requires a local user session",
        ));
    };
    let Path(id) = path.map_err(|_| ApiError::NotFound("session not found"))?;
    state.auth.revoke_user_session(&user.id, &id).await?;
    Ok(json_response(json!({ "ok": true })))
}
