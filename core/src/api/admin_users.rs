use super::{json_response, middleware::Principal, ApiError, AppState};

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::auth::{CreateUserInput, LibraryAccess, UpdateUserInput, UserRole};

pub(super) async fn admin_list_users(State(state): State<AppState>) -> Response {
    json_response(json!({ "users": state.auth.list_users() }))
}

#[derive(Deserialize)]
pub(super) struct CreateUserRequest {
    username: String,
    display_name: Option<String>,
    password: String,
    role: UserRole,
    #[serde(default)]
    disabled: bool,
    library_access: LibraryAccess,
}

pub(super) async fn admin_create_user(
    State(state): State<AppState>,
    payload: Result<Json<CreateUserRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid user payload"))?;
    let user = state
        .auth
        .create_user(CreateUserInput {
            username: payload.username,
            display_name: payload.display_name,
            password: payload.password,
            role: payload.role,
            disabled: payload.disabled,
            library_access: payload.library_access,
        })
        .await?;
    let mut response = json_response(json!({ "user": user }));
    *response.status_mut() = StatusCode::CREATED;
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct UpdateUserRequest {
    display_name: Option<String>,
    role: UserRole,
    disabled: bool,
    library_access: LibraryAccess,
}

pub(super) async fn admin_update_user(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<UpdateUserRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid user payload"))?;
    let user = state
        .auth
        .update_user(
            principal.actor_user_id(),
            &id,
            UpdateUserInput {
                display_name: payload.display_name,
                role: payload.role,
                disabled: payload.disabled,
                library_access: payload.library_access,
            },
        )
        .await?;
    Ok(json_response(json!({ "user": user })))
}

#[derive(Deserialize)]
pub(super) struct ResetPasswordRequest {
    new_password: String,
}

pub(super) async fn admin_reset_user_password(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
    payload: Result<Json<ResetPasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    let Json(payload) = payload.map_err(|_| ApiError::BadRequest("invalid password payload"))?;
    state
        .auth
        .reset_user_password(
            principal.actor_user_id(),
            &id,
            principal.session_id(),
            &payload.new_password,
        )
        .await?;
    Ok(json_response(json!({ "ok": true })))
}

pub(super) async fn admin_delete_user(
    State(state): State<AppState>,
    Extension(principal): Extension<Principal>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let Path(id) = path.map_err(|_| ApiError::UserNotFound)?;
    state
        .auth
        .delete_user(principal.actor_user_id(), &id)
        .await?;
    Ok(json_response(json!({ "ok": true })))
}
