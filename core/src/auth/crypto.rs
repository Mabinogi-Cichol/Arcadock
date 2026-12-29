use std::sync::OnceLock;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use crate::util::hex_encode;

use super::{AuthError, SessionRecord};

const MAX_USER_AGENT_CHARS: usize = 256;
const ARGON2_M_COST: u32 = 19_456;
const ARGON2_T_COST: u32 = 2;
const ARGON2_P_COST: u32 = 1;

static DUMMY_HASH: OnceLock<String> = OnceLock::new();

pub(super) fn validate_username(raw: &str) -> Result<String, AuthError> {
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

pub(super) fn normalize_display_name(raw: Option<&str>, fallback: &str) -> String {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value.chars().take(64).collect(),
        None => fallback.to_owned(),
    }
}

pub(super) fn validate_password(password: &str) -> Result<(), AuthError> {
    let count = password.chars().count();
    if !(8..=128).contains(&count) {
        return Err(AuthError::InvalidPassword);
    }
    Ok(())
}

pub(super) fn new_session(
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

pub(super) fn enforce_session_limit(
    sessions: &mut Vec<SessionRecord>,
    user_id: &str,
    max_per_user: usize,
) {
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

pub(super) async fn hash_password_blocking(password: String) -> Result<String, AuthError> {
    tokio::task::spawn_blocking(move || hash_password_sync(&password))
        .await
        .map_err(|_| AuthError::Storage("password hashing task failed".into()))?
}

pub(super) async fn verify_password_blocking(password: String, encoded_hash: String) -> bool {
    tokio::task::spawn_blocking(move || verify_password_sync(&password, &encoded_hash))
        .await
        .unwrap_or(false)
}

pub(super) fn dummy_password_hash() -> &'static str {
    DUMMY_HASH.get_or_init(|| {
        hash_password_sync("arcadock-dummy-timing-guard")
            .expect("dummy Argon2id hash generation succeeds")
    })
}

fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

pub(super) fn random_prefixed_id(prefix: &str, num_bytes: usize) -> String {
    format!("{prefix}{}", random_hex(num_bytes))
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

pub(super) fn parse_rfc3339_utc(value: &str) -> Option<i128> {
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
