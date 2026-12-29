use serde_json::json;

use crate::auth::{LibraryAccess, SessionRecord, UserRecord, UserRole};
use crate::plugin::settings::{NetworkSettings, PluginSettingsEntry};

use super::super::{Db, StoredJob, StoredJobItem};
use super::{open_db, CREATED, UPDATED};

fn job(id: &str, library_id: &str, status: &str) -> StoredJob {
    StoredJob {
        id: id.into(),
        job_type: "scrape".into(),
        library_id: library_id.into(),
        status: status.into(),
        total: 2,
        processed: 0,
        created_at: CREATED.into(),
        finished_at: None,
    }
}

#[test]
fn users_and_sessions_upsert_lookup_update_and_cascade() {
    let (_temp, db) = open_db();
    let mut user = UserRecord {
        id: "user-1".into(),
        username: "Admin".into(),
        display_name: "管理员".into(),
        role: UserRole::Admin,
        disabled: false,
        password_hash: "fixture-password-hash".into(),
        library_access: LibraryAccess::all(),
        preferences: Default::default(),
        created_at: CREATED.into(),
        updated_at: CREATED.into(),
    };
    let mut session = SessionRecord {
        id: "session-1".into(),
        token_hash: "fixture-token-hash".into(),
        user_id: user.id.clone(),
        remember_me: false,
        user_agent: "fixture-client".into(),
        created_at: CREATED.into(),
        last_used_at: CREATED.into(),
    };

    assert!(db.upsert_session(&session).is_err());
    db.upsert_user(&user).unwrap();
    assert_eq!(
        db.get_user_by_username("aDMIN").unwrap().unwrap().id,
        user.id
    );
    let mut duplicate = user.clone();
    duplicate.id = "duplicate-user".into();
    duplicate.username = "admin".into();
    assert!(db.upsert_user(&duplicate).is_err());

    db.upsert_session(&session).unwrap();
    user.display_name = "普通用户".into();
    user.role = UserRole::User;
    user.disabled = true;
    user.updated_at = UPDATED.into();
    db.upsert_user(&user).unwrap();
    let stored = db.get_user(&user.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        serde_json::to_value(&user).unwrap()
    );
    assert_eq!(db.list_users().unwrap().len(), 1);
    assert_eq!(db.list_sessions().unwrap().len(), 1);

    session.token_hash = "rotated-fixture-token-hash".into();
    session.remember_me = true;
    db.upsert_session(&session).unwrap();
    assert!(!db
        .update_session_last_used("missing-session", UPDATED)
        .unwrap());
    assert!(db.update_session_last_used(&session.id, UPDATED).unwrap());
    session.last_used_at = UPDATED.into();
    let stored = db
        .get_session_by_token_hash(&session.token_hash)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(stored).unwrap(),
        serde_json::to_value(&session).unwrap()
    );

    assert!(db.delete_session(&session.id).unwrap());
    assert!(!db.delete_session(&session.id).unwrap());
    assert!(db
        .get_session_by_token_hash(&session.token_hash)
        .unwrap()
        .is_none());
    db.upsert_session(&session).unwrap();
    assert!(db.delete_user(&user.id).unwrap());
    assert!(!db.delete_user(&user.id).unwrap());
    assert!(db.get_user(&user.id).unwrap().is_none());
    assert!(db.list_sessions().unwrap().is_empty());
}

#[test]
fn plugin_network_and_plugin_settings_insert_and_update() {
    let (_temp, db) = open_db();
    assert!(db.get_plugin_network_settings().unwrap().is_none());
    assert!(db.get_plugin_settings("steam").unwrap().is_none());
    let mut network = NetworkSettings::default();
    db.upsert_plugin_network_settings(&network, CREATED)
        .unwrap();
    assert_eq!(
        db.get_plugin_network_settings()
            .unwrap()
            .unwrap()
            .settings
            .request_timeout_secs,
        15
    );
    network.proxy_url = "http://localhost:8080".into();
    network.request_timeout_secs = 25;
    db.upsert_plugin_network_settings(&network, UPDATED)
        .unwrap();
    let stored = db.get_plugin_network_settings().unwrap().unwrap();
    assert!(stored.settings == network);
    assert_eq!(stored.updated_at, UPDATED);

    let mut settings = PluginSettingsEntry::default();
    db.upsert_plugin_settings("steam", &settings, CREATED)
        .unwrap();
    db.upsert_plugin_settings("vndb", &settings, CREATED)
        .unwrap();
    assert!(
        db.get_plugin_settings("steam")
            .unwrap()
            .unwrap()
            .settings
            .enabled
    );
    settings.enabled = false;
    settings
        .values
        .insert("selection".into(), json!(["中文", 123, true]));
    db.upsert_plugin_settings("steam", &settings, UPDATED)
        .unwrap();
    let stored = db.get_plugin_settings("steam").unwrap().unwrap();
    assert_eq!(stored.plugin_id, "steam");
    assert!(stored.settings == settings);
    assert_eq!(stored.updated_at, UPDATED);
    let all = db.list_plugin_settings().unwrap();
    assert_eq!(all.len(), 2);
    assert!(all[1].settings.enabled);
}

#[test]
fn jobs_and_items_persist_and_interrupted_jobs_are_failed() {
    let (temp, db) = open_db();
    let queued = job("queued", "a", "queued");
    let mut running = job("running", "a", "queued");
    let mut completed = job("completed", "b", "running");
    db.create_job(&queued).unwrap();
    db.create_job(&running).unwrap();
    db.create_job(&completed).unwrap();
    assert!(db.create_job(&queued).is_err());
    db.update_job(&running.id, "running", 5, 2, None).unwrap();
    running.status = "running".into();
    running.total = 5;
    running.processed = 2;
    db.update_job(&completed.id, "completed", 2, 2, Some(CREATED))
        .unwrap();
    completed.status = "completed".into();
    completed.processed = 2;
    completed.finished_at = Some(CREATED.into());
    assert_eq!(db.get_job(&running.id).unwrap(), Some(running));
    assert_eq!(db.recent_jobs(Some("a"), 1).unwrap()[0].id, "running");
    assert_eq!(db.recent_jobs(None, 1).unwrap()[0].id, "completed");

    let items = [
        StoredJobItem {
            item_id: "game-a".into(),
            status: "failed".into(),
            warnings: vec!["插件错误".into()],
        },
        StoredJobItem {
            item_id: "game-b".into(),
            status: "succeeded".into(),
            warnings: Vec::new(),
        },
    ];
    db.append_job_items("running", &items).unwrap();
    assert!(db.append_job_items("missing", &items).is_err());
    drop(db);

    let db = Db::open(&temp.path().join("arcadock.db")).unwrap();
    assert_eq!(db.list_job_items("running").unwrap(), items);
    assert_eq!(db.fail_interrupted_jobs(UPDATED).unwrap(), 2);
    assert_eq!(db.fail_interrupted_jobs(UPDATED).unwrap(), 0);
    assert_eq!(db.get_job("completed").unwrap(), Some(completed));
    for id in ["queued", "running"] {
        let failed = db.get_job(id).unwrap().unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.finished_at.as_deref(), Some(UPDATED));
    }
    assert_eq!(db.get_job("running").unwrap().unwrap().processed, 2);
}

#[test]
fn job_pruning_retains_one_hundred_terminal_jobs_and_active_jobs() {
    let (_temp, db) = open_db();
    db.create_job(&job("queued", "a", "queued")).unwrap();
    db.create_job(&job("running", "b", "running")).unwrap();
    let statuses = ["completed", "failed", "cancelled"];
    for index in 0..103 {
        let status = statuses[index % statuses.len()];
        let mut entry = job(&format!("job-{index:03}"), "a", status);
        entry.created_at = format!("2026-12-21T01:{:02}:{:02}Z", index / 60, index % 60);
        entry.finished_at = Some(UPDATED.into());
        db.create_job(&entry).unwrap();
    }
    let items = [StoredJobItem {
        item_id: "game-a".into(),
        status: "succeeded".into(),
        warnings: Vec::new(),
    }];
    db.append_job_items("job-000", &items).unwrap();
    db.append_job_items("job-003", &items).unwrap();

    assert_eq!(db.prune_job_history().unwrap(), 3);
    assert_eq!(db.prune_job_history().unwrap(), 0);
    let history = db.recent_jobs(None, 200).unwrap();
    assert_eq!(history.len(), 102);
    assert_eq!(history[0].id, "job-102");
    assert_eq!(history[99].id, "job-003");
    assert!(db.get_job("job-002").unwrap().is_none());
    assert!(db.get_job("queued").unwrap().is_some());
    assert!(db.get_job("running").unwrap().is_some());
    assert!(db.list_job_items("job-000").unwrap().is_empty());
    assert_eq!(db.list_job_items("job-003").unwrap(), items);
}
