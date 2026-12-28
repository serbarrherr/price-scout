//! Logging in, and the management of users by the administrator.

use std::time::Instant;

use axum::{
    Extension, Json,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{info, warn};

use super::{Api, ApiError, read_body};
use crate::{
    auth::{
        TokenHash, hash_token, is_acceptable_password, new_token, normalize_name,
        temporary_password,
    },
    db::User,
    monitor::unix_now,
};

// `Debug` is not derived for anything here that holds a password or a token.
#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
}

#[derive(Serialize)]
pub struct Session {
    token: String,
    user: User,
}

/// Tells the app whether to offer creating the administrator.
pub async fn setup_status(State(api): State<Api>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "needed": !api.db.has_admin().await? })))
}

/// Creates the administrator. Only works once.
pub async fn setup(
    State(api): State<Api>,
    body: Result<Json<Credentials>, JsonRejection>,
) -> Result<(StatusCode, Json<Session>), ApiError> {
    let body = read_body(body)?;
    let already_done = || {
        ApiError(
            StatusCode::CONFLICT,
            "the administrator already exists".into(),
        )
    };
    if api.db.has_admin().await? {
        return Err(already_done());
    }
    let name = valid_name(&body.username)?;
    check_password(&body.password)?;
    let hash = api.passwords.hash(body.password).await?;
    if !api.db.create_admin(&name, &hash, unix_now()).await? {
        return Err(already_done());
    }
    info!("administrator created");
    let session = open_session(&api, &name, &hash).await?;
    Ok((StatusCode::CREATED, Json(session)))
}

pub async fn log_in(
    State(api): State<Api>,
    body: Result<Json<Credentials>, JsonRejection>,
) -> Result<Json<Session>, ApiError> {
    let body = read_body(body)?;
    // The same answer whatever is wrong, so it does not reveal who has an account.
    let name = normalize_name(&body.username).ok_or_else(wrong_credentials)?;
    let hash = verify(&api, &name, body.password).await?;
    Ok(Json(open_session(&api, &name, &hash).await?))
}

pub async fn log_out(
    State(api): State<Api>,
    Extension(token): Extension<TokenHash>,
) -> Result<StatusCode, ApiError> {
    api.db.close_session(&token).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn me(Extension(user): Extension<User>) -> Json<User> {
    Json(user)
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

pub async fn change_password(
    State(api): State<Api>,
    Extension(user): Extension<User>,
    Extension(token): Extension<TokenHash>,
    body: Result<Json<PasswordChange>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let body = read_body(body)?;
    check_password(&body.new)?;
    if body.new == body.current {
        return Err(invalid("the new password must be different"));
    }
    verify(&api, &user.name, body.current)
        .await
        .map_err(|error| {
            // 401 would make the app believe that the session is over.
            if error.0 == StatusCode::UNAUTHORIZED {
                invalid("the current password is wrong")
            } else {
                error
            }
        })?;
    let hash = api.passwords.hash(body.new).await?;
    api.db.change_password(user.id, &hash, &token).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_users(State(api): State<Api>) -> Result<Json<Vec<User>>, ApiError> {
    Ok(Json(api.db.users().await?))
}

#[derive(Deserialize)]
pub struct NewUser {
    username: String,
}

/// Creates a user and returns the temporary password to give them. It is not
/// stored, so it cannot be seen again.
pub async fn create_user(
    State(api): State<Api>,
    body: Result<Json<NewUser>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let name = valid_name(&read_body(body)?.username)?;
    let password = temporary_password();
    let hash = api.passwords.hash(password.clone()).await?;
    let user = api.db.create_user(&name, &hash, unix_now()).await?;
    let user = user.ok_or_else(|| ApiError(StatusCode::CONFLICT, "that name is taken".into()))?;
    info!(user = user.id, "user created");
    let answer = json!({ "user": user, "password": password });
    Ok((StatusCode::CREATED, Json(answer)))
}

pub async fn reset_password(
    State(api): State<Api>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let password = temporary_password();
    let hash = api.passwords.hash(password.clone()).await?;
    found(api.db.reset_password(id, &hash).await?)?;
    info!(user = id, "password reset");
    Ok(Json(json!({ "password": password })))
}

#[derive(Deserialize)]
pub struct Access {
    active: bool,
}

pub async fn set_access(
    State(api): State<Api>,
    Path(id): Path<i64>,
    body: Result<Json<Access>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let active = read_body(body)?.active;
    found(api.db.set_active(id, active).await?)?;
    info!(user = id, active, "access changed");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_user(
    State(api): State<Api>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    found(api.db.remove_user(id).await?)?;
    info!(user = id, "user removed");
    Ok(StatusCode::NO_CONTENT)
}

/// Returns the hash that the password was checked against.
async fn verify(api: &Api, name: &str, password: String) -> Result<String, ApiError> {
    if !api.throttle.try_begin(name, Instant::now()) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "too many attempts, wait a minute".into(),
        ));
    }
    let expected = api.db.password_hash(name).await?;
    let correct = api.passwords.verify(password, expected.clone()).await?;
    match expected {
        Some(hash) if correct => {
            api.throttle.succeeded(name);
            Ok(hash)
        }
        _ => {
            // Without the name, as people sometimes type their password there.
            warn!("rejected a wrong user name or password");
            Err(wrong_credentials())
        }
    }
}

async fn open_session(api: &Api, name: &str, hash: &str) -> Result<Session, ApiError> {
    let token = new_token();
    let user = api
        .db
        .open_session(name, hash, &hash_token(&token), unix_now())
        .await?
        .ok_or_else(wrong_credentials)?;
    Ok(Session { token, user })
}

fn valid_name(name: &str) -> Result<String, ApiError> {
    normalize_name(name).ok_or_else(|| {
        invalid("the name needs 3 to 32 letters without accents, digits, dots or dashes")
    })
}

fn check_password(password: &str) -> Result<(), ApiError> {
    if is_acceptable_password(password) {
        Ok(())
    } else {
        Err(invalid("the password needs at least 12 characters"))
    }
}

fn found(exists: bool) -> Result<(), ApiError> {
    let missing = || ApiError(StatusCode::NOT_FOUND, "user not found".into());
    exists.then_some(()).ok_or_else(missing)
}

fn invalid(reason: &str) -> ApiError {
    ApiError(StatusCode::UNPROCESSABLE_ENTITY, reason.into())
}

fn wrong_credentials() -> ApiError {
    ApiError(
        StatusCode::UNAUTHORIZED,
        "wrong user name or password".into(),
    )
}
