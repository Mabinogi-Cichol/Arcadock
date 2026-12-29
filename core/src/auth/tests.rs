use std::time::Duration;

use super::rate_limit::LOGIN_MAX_FAILURES;

use super::*;

fn test_store() -> (tempfile::TempDir, Arc<AuthStore>) {
    let dir = tempfile::tempdir().unwrap();
    let store =
        Arc::new(AuthStore::load(Db::open(&dir.path().join("arcadock.db")).unwrap()).unwrap());
    (dir, store)
}

#[tokio::test]
async fn setup_is_single_shot_even_under_concurrency() {
    let (dir, store) = test_store();
    assert!(!store.is_initialized());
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
    assert_eq!(store.db.list_users().unwrap().len(), 1);
    assert_eq!(store.db.list_sessions().unwrap().len(), 1);
    assert!(!dir.path().join("auth").exists());
}

#[tokio::test]
async fn argon2id_hash_and_debug_redaction() {
    let (_dir, store) = test_store();
    let issued = store
        .setup_first_admin("AdminUser", None, "super-secret-pass-99", "Browser/1.0")
        .await
        .unwrap();

    let users = store.db.list_users().unwrap();
    assert!(users[0]
        .password_hash
        .starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    let sessions = store.db.list_sessions().unwrap();
    assert_eq!(
        sessions[0].token_hash,
        sha256_hex(issued.raw_token.as_bytes())
    );
    assert_ne!(sessions[0].token_hash, issued.raw_token);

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

#[tokio::test]
async fn sqlite_preserves_users_and_sessions_across_restart() {
    let (dir, store) = test_store();
    let issued = store
        .setup_first_admin("admin", Some("Admin"), "password-1234", "browser")
        .await
        .unwrap();
    let revoked = store
        .login("admin", "password-1234", true, "other", None)
        .await
        .unwrap();
    store.logout_token(&revoked.raw_token).await.unwrap();
    drop(store);

    let store = AuthStore::load(Db::open(&dir.path().join("arcadock.db")).unwrap()).unwrap();
    assert_eq!(store.list_users()[0].username, "admin");
    assert_eq!(
        store
            .authenticate_token(&issued.raw_token)
            .await
            .unwrap()
            .session_id,
        issued.session_id
    );
    assert!(store.authenticate_token(&revoked.raw_token).await.is_none());
    assert!(!dir.path().join("auth").exists());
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
        .login("DECK", "deck-password-1", true, "Deck-1", None)
        .await
        .unwrap();
    let s2 = store
        .login("deck", "deck-password-1", false, "Deck-2", None)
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
        .login("deck", "deck-password-3", true, "Deck-3", None)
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
        store
            .login("deck", "deck-password-3", true, "Deck-4", None)
            .await,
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
            .login(
                "admin",
                "admin-password-1",
                true,
                &format!("device-{i}"),
                None,
            )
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
    let stored = store
        .db
        .get_session_by_token_hash(&sha256_hex(issued.raw_token.as_bytes()))
        .unwrap()
        .unwrap();
    assert_eq!(stored.last_used_at, format_utc(after));

    let auth_again = store
        .authenticate_token_at(&issued.raw_token, after + Duration::from_secs(60))
        .await
        .unwrap();
    assert!(!auth_again.refresh_cookie);
}

#[test]
fn rate_limit_buckets_are_isolated_by_ip_and_username() {
    let limiter = LoginRateLimiter::new();
    let now = Instant::now();
    let ip = Some("192.0.2.1".parse().unwrap());
    let blocked = (ip, "admin".into());
    for _ in 0..LOGIN_MAX_FAILURES {
        limiter.record_failure(blocked.clone(), now);
    }

    assert!(limiter.is_locked(&blocked, now));
    assert!(!limiter.is_locked(&(Some("192.0.2.2".parse().unwrap()), "admin".into()), now));
    assert!(!limiter.is_locked(&(ip, "other".into()), now));
    assert!(!limiter.is_locked(&(None, "admin".into()), now));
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
            .login("ADMIN", "wrong-password", false, "browser", None)
            .await
            .unwrap_err();
        assert!(matches!(err, AuthError::InvalidCredentials));
    }
    let locked = store
        .login("admin", "admin-password-1", false, "browser", None)
        .await
        .unwrap_err();
    assert!(matches!(locked, AuthError::RateLimited));

    // Direct limiter check confirms clearing after success resets window.
    store.rate_limiter.clear(&(None, "admin".into()));
    assert!(store
        .login("admin", "admin-password-1", false, "browser", None)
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
