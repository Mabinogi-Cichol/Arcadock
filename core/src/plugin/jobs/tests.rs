use super::*;
use crate::catalog;
use std::sync::RwLock;
use std::time::Duration;

async fn wait_until(
    jobs: &ScrapeJobManager,
    id: &str,
    done: impl Fn(&ScrapeJobSnapshot) -> bool,
) -> ScrapeJobSnapshot {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let job = jobs.get_job(id).unwrap();
            if done(&job) {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("job reached expected state")
}

#[tokio::test]
async fn job_prefetches_each_declared_builtin_and_keeps_shared_ids_separate() {
    use crate::config::{LibraryConfig, ScanConfig, ScanMode};
    use crate::plugin::{LoadedPlugin, PluginManifest, PluginRegistry, PluginScript, PluginSource};
    use serde_json::{json, Value};
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let repo = dir.path().join("repo");
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "pc".into(),
        name: "PC".into(),
        paths: vec![repo.clone()],
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig {
            providers: vec!["first".into(), "second".into()],
            ..Default::default()
        },
    };
    let items = ["x42", "43"].map(|bound_id| {
        let root = repo.join(bound_id);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("game.exe"), "game").unwrap();
        let id = catalog::compute_item_id(&library.id, &root);
        let meta = data.join("meta").join(&id);
        fs::create_dir_all(&meta).unwrap();
        fs::write(
            meta.join("meta.json"),
            json!({"schema_version": 1, "external_ids": {"key-a": bound_id, "key-b": bound_id}})
                .to_string(),
        )
        .unwrap();
        id
    });
    let catalog = Arc::new(RwLock::new(catalog::scan(
        std::slice::from_ref(&library),
        &data,
    )));
    let scraper = Arc::new(ScraperManager::load(data.clone(), catalog).await.unwrap());
    scraper.seed_test_library(&library);
    let registry = scraper.registry();
    let plugins = [("first", "key-a", "title"), ("second", "key-b", "summary")]
        .into_iter()
        .map(|(provider, key, field)| {
            let manifest = PluginManifest::parse(
                &format!(
                    r#"
api_version = 1
id = "{provider}"
name = "{provider}"
version = "1"
capabilities = ["metadata"]
external_id_key = "{key}"
allowed_hosts = ["example.com"]
id_patterns = [{{ prefix = "x", include_prefix = true, digit_lengths = [2] }}]
batch_fetch = true
"#
                ),
                Some(provider),
            )
            .unwrap();
            let script = PluginScript::new(format!(
                r#"
return {{
  search = function() error("expected a bound ID") end,
  fetch_batch = function(_, ids)
    assert(#ids == 2 and ids[1] == "43" and ids[2] == "x42")
    return {{["43"] = "{provider}:43", x42 = "{provider}:x42"}}
  end,
  fetch = function(_, req)
    assert(req.batch_row == "{provider}:" .. req.id)
    return {{external_id = req.id, metadata = {{{field} = req.batch_row}}}}
  end
}}
"#
            ));
            (
                provider.into(),
                Arc::new(LoadedPlugin {
                    manifest,
                    source: PluginSource::Builtin,
                    script: Arc::new(script),
                }),
            )
        })
        .collect();
    *scraper.registry.write().unwrap() = Arc::new(PluginRegistry {
        plugins,
        settings: registry.settings.clone(),
        transport: registry.transport.clone(),
        errors: Vec::new(),
    });

    let jobs = Arc::new(ScrapeJobManager::load(scraper.db.clone()).unwrap());
    let id = jobs
        .start_library_job(scraper, library.id, items.to_vec(), library.scraper, None)
        .unwrap()
        .summary
        .id;
    let result = wait_until(&jobs, &id, |job| {
        matches!(
            job.summary.status,
            ScrapeJobStatus::Completed | ScrapeJobStatus::Failed
        )
    })
    .await;
    assert!(matches!(result.summary.status, ScrapeJobStatus::Completed));
    assert_eq!(result.summary.processed, 2);
    for item in result.items {
        assert!(matches!(item.status, ScrapeItemStatus::Succeeded));
        assert!(item.warnings.is_empty(), "{:?}", item.warnings);
    }
    for (item, bound_id) in items.iter().zip(["x42", "43"]) {
        let meta: Value = serde_json::from_slice(
            &fs::read(data.join("meta").join(item).join("meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(meta["title"], format!("first:{bound_id}"));
        assert_eq!(meta["summary"], format!("second:{bound_id}"));
    }
}

#[test]
fn startup_fails_queued_and_running_jobs_and_loads_their_items() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arcadock.db");
    let db = Db::open(&path).unwrap();
    for (index, status) in ["queued", "running"].into_iter().enumerate() {
        let id = format!("scrape-{:016x}", index + 1);
        db.create_job(&StoredJob {
            id: id.clone(),
            job_type: "scrape".into(),
            library_id: "pc".into(),
            status: status.into(),
            total: 3,
            processed: 0,
            created_at: format_utc(SystemTime::now()),
            finished_at: None,
        })
        .unwrap();
        if status == "running" {
            db.record_job_items(
                &id,
                &["game", "second"].map(|item_id| StoredJobItem {
                    item_id: item_id.into(),
                    status: "succeeded".into(),
                    warnings: vec!["warning".into()],
                }),
            )
            .unwrap();
        }
    }
    drop(db);
    let db = Db::open(&path).unwrap();
    let jobs = ScrapeJobManager::load(db.clone()).unwrap();
    let summaries = jobs.list_jobs();
    assert_eq!(summaries.len(), 2);
    for job in &summaries {
        assert!(matches!(job.status, ScrapeJobStatus::Failed));
        assert!(db.get_job(&job.id).unwrap().unwrap().finished_at.is_some());
    }
    let running = jobs.get_job(&summaries[0].id).unwrap();
    assert_eq!(running.summary.processed, 2);
    assert_eq!(running.items[0].item_id, "game");
    assert_eq!(running.items[0].warnings, ["warning"]);
    assert_eq!(running.items[1].item_id, "second");
}

#[tokio::test]
async fn finish_job_storage_error_releases_library_for_next_job() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Arc::new(RwLock::new(catalog::empty_from_config(&[], dir.path())));
    let path = dir.path().join("arcadock.db");
    let db = Db::open(&path).unwrap();
    let scraper = Arc::new(ScraperManager::new(
        dir.path().into(),
        catalog,
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let jobs = Arc::new(ScrapeJobManager::load(db.clone()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_finish BEFORE UPDATE OF finished_at ON jobs
             WHEN NEW.finished_at IS NOT NULL
             BEGIN SELECT RAISE(ABORT, 'cannot finish job'); END;",
        )
        .unwrap();

    let start = || {
        jobs.start_library_job(
            scraper.clone(),
            "pc".into(),
            Vec::new(),
            ScraperConfig::default(),
            None,
        )
        .unwrap()
        .summary
        .id
    };
    let first = start();
    wait_until(&jobs, &first, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Failed)
    })
    .await;
    let stored = db.get_job(&first).unwrap().unwrap();
    assert_eq!(stored.status, "running");
    assert!(stored.finished_at.is_none());

    connection
        .execute_batch("DROP TRIGGER reject_finish")
        .unwrap();
    let next = start();
    assert_ne!(first, next);
    wait_until(&jobs, &next, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Completed)
    })
    .await;
    assert_eq!(db.get_job(&next).unwrap().unwrap().status, "completed");
    let reloaded = ScrapeJobManager::load(db).unwrap();
    assert!(matches!(
        reloaded.get_job(&first).unwrap().summary.status,
        ScrapeJobStatus::Failed
    ));
}

#[tokio::test]
async fn progress_storage_errors_release_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arcadock.db");
    let db = Db::open(&path).unwrap();
    let catalog = Arc::new(RwLock::new(catalog::empty_from_config(&[], dir.path())));
    let scraper = Arc::new(ScraperManager::new(
        dir.path().into(),
        catalog,
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let jobs = Arc::new(ScrapeJobManager::load(db.clone()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER reject_running BEFORE UPDATE OF status ON jobs
             WHEN NEW.status = 'running'
             BEGIN SELECT RAISE(ABORT, 'cannot mark running'); END;
             CREATE TRIGGER reject_item BEFORE INSERT ON job_items
             WHEN NEW.item_id = 'rejected'
             BEGIN SELECT RAISE(ABORT, 'cannot record item'); END;",
        )
        .unwrap();
    let start = |library: &str, items: &[&str]| {
        jobs.start_library_job(
            scraper.clone(),
            library.into(),
            items.iter().map(|item| (*item).into()).collect(),
            Default::default(),
            None,
        )
        .unwrap()
        .summary
        .id
    };
    let rejected_start = start("pc", &["one"]);
    let failed = |job: &ScrapeJobSnapshot| matches!(job.summary.status, ScrapeJobStatus::Failed);
    assert_eq!(
        wait_until(&jobs, &rejected_start, failed)
            .await
            .summary
            .processed,
        0
    );
    assert_eq!(
        db.get_job(&rejected_start).unwrap().unwrap().status,
        "failed"
    );
    connection
        .execute_batch("DROP TRIGGER reject_running")
        .unwrap();

    let rejected = start("pc", &["rejected"]);
    let other = start("other", &["independent"]);
    let rejected_result = wait_until(&jobs, &rejected, failed).await;
    assert_eq!(rejected_result.summary.processed, 0);
    assert!(rejected_result.items.is_empty());
    assert_eq!(db.get_job(&rejected).unwrap().unwrap().processed, 0);
    assert!(db.list_job_items(&rejected).unwrap().is_empty());
    let completed =
        |job: &ScrapeJobSnapshot| matches!(job.summary.status, ScrapeJobStatus::Completed);
    wait_until(&jobs, &other, completed).await;
    let next = start("pc", &["one"]);
    wait_until(&jobs, &next, completed).await;
    assert_eq!(jobs.results.available_permits(), RESULT_CAPACITY);
}

#[tokio::test]
async fn progress_batches_ready_results_and_rolls_back_a_rejected_batch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arcadock.db");
    let db = Db::open(&path).unwrap();
    let jobs = ScrapeJobManager::load(db.clone()).unwrap();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE progress_writes (job_id TEXT, batch_size INTEGER);
             CREATE TRIGGER count_progress AFTER UPDATE OF processed ON jobs
             WHEN NEW.processed > OLD.processed
             BEGIN INSERT INTO progress_writes VALUES (NEW.id, NEW.processed - OLD.processed); END;
             CREATE TRIGGER reject_batch_item BEFORE INSERT ON job_items
             WHEN NEW.job_id = 'fault' AND NEW.item_id = '9'
             BEGIN SELECT RAISE(ABORT, 'cannot record item'); END;",
        )
        .unwrap();
    for (id, total, should_fail) in [("full", 100, false), ("fault", 16, true)] {
        let (cancel, cancelled) = watch::channel(false);
        let (stop, stopped) = watch::channel(false);
        let summary = ScrapeJobSummary {
            id: id.into(),
            library_id: "pc".into(),
            status: ScrapeJobStatus::Running,
            created_at: format_utc(SystemTime::now()),
            total,
            processed: 0,
        };
        db.create_job(&StoredJob {
            id: id.into(),
            library_id: summary.library_id.clone(),
            job_type: "scrape".into(),
            status: "running".into(),
            total: total as u64,
            processed: 0,
            created_at: summary.created_at.clone(),
            finished_at: None,
        })
        .unwrap();
        jobs.jobs.lock().unwrap().active.insert(
            id.into(),
            ActiveJob {
                snapshot: ScrapeJobSnapshot {
                    summary,
                    items: Vec::new(),
                },
                cancel,
            },
        );
        let (send, receive) = mpsc::channel(RESULT_CAPACITY);
        let feed = async {
            for index in 0..total {
                let reservation = jobs.results.clone().acquire_owned().await.unwrap();
                let item = ScrapeJobItem {
                    item_id: index.to_string(),
                    item_title: None,
                    status: ScrapeItemStatus::Succeeded,
                    warnings: Vec::new(),
                };
                send.send((reservation, Ok(Some(item)))).await.unwrap();
            }
            drop(send);
        };
        let (_, failed) = tokio::join!(feed, jobs.persist_results(id, receive, cancelled, stop));
        assert_eq!(failed, should_fail);
        assert_eq!(*stopped.borrow(), should_fail);
        let batch_sizes = connection
            .prepare("SELECT batch_size FROM progress_writes WHERE job_id = ?1 ORDER BY rowid")
            .unwrap()
            .query_map([id], |row| row.get::<_, usize>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let expected_batches = if should_fail {
            vec![8]
        } else {
            [vec![8; 12], vec![4]].concat()
        };
        assert_eq!(batch_sizes, expected_batches);
        let processed: usize = expected_batches.iter().sum();
        assert_eq!(db.get_job(id).unwrap().unwrap().processed, processed as u64);
        assert_eq!(jobs.get_job(id).unwrap().summary.processed, processed);
        let stored = db.list_job_items(id).unwrap();
        assert_eq!(stored.len(), processed);
        for (index, item) in stored.iter().enumerate() {
            assert_eq!(item.item_id, index.to_string());
        }
        assert_eq!(jobs.results.available_permits(), RESULT_CAPACITY);
    }
}

#[tokio::test]
async fn retains_one_hundred_terminal_jobs_and_keeps_active_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Arc::new(RwLock::new(catalog::empty_from_config(&[], dir.path())));
    let db = Db::open(&dir.path().join("arcadock.db")).unwrap();
    let scraper = Arc::new(ScraperManager::new(
        dir.path().into(),
        catalog,
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let jobs = Arc::new(ScrapeJobManager::load(db.clone()).unwrap());
    let permits = jobs.permits.acquire_many(CONCURRENCY as u32).await.unwrap();
    let start = |library: &str, items| {
        jobs.start_library_job(
            scraper.clone(),
            library.into(),
            items,
            ScraperConfig::default(),
            None,
        )
        .unwrap()
        .summary
        .id
    };
    let active = start("active", vec!["pending".to_string()]);
    let mut history = Vec::new();
    for _ in 0..=JOB_HISTORY_LIMIT as usize {
        let id = start("finished", Vec::new());
        wait_until(&jobs, &id, |job| {
            matches!(job.summary.status, ScrapeJobStatus::Completed)
        })
        .await;
        history.push(id);
    }
    assert!(jobs.get_job(&history[0]).is_none());
    assert!(jobs.get_job(&history[1]).is_some());
    assert_eq!(jobs.list_jobs().len(), JOB_HISTORY_LIMIT as usize + 1);
    assert_eq!(jobs.list_jobs()[0].id, history[JOB_HISTORY_LIMIT as usize]);
    assert!(jobs.list_jobs().iter().any(|job| job.id == active));
    assert_eq!(
        db.recent_jobs(None, JOB_HISTORY_LIMIT + 2).unwrap().len(),
        JOB_HISTORY_LIMIT as usize + 1
    );
    jobs.cancel_job(&active).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while jobs.get_job(&active).is_some() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(jobs.list_jobs().len(), JOB_HISTORY_LIMIT as usize);
    drop(permits);
}

#[tokio::test]
async fn waiting_library_gets_the_next_turn_and_active_library_conflicts() {
    use crate::config::{LibraryConfig, ScanConfig, ScanMode};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("games");
    for name in ["First", "Second", "Third"] {
        std::fs::create_dir_all(source.join(name)).unwrap();
    }
    let data = dir.path().join("data");
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "large".into(),
        name: "Large".into(),
        paths: vec![source],
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..Default::default()
        },
        scraper: Default::default(),
    };
    let catalog = catalog::scan(&[library], &data);
    let first = catalog.games[0].id.clone();
    let second = catalog.games[1].id.clone();
    let third = catalog.games[2].id.clone();
    let db = Db::open(&data.join("arcadock.db")).unwrap();
    let scraper = Arc::new(ScraperManager::new(
        data,
        Arc::new(RwLock::new(catalog)),
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let first_lock = scraper.lock_item(&first).await;
    let second_lock = scraper.lock_item(&second).await;
    let third_lock = scraper.lock_item(&third).await;
    let jobs = Arc::new(ScrapeJobManager::load(db).unwrap());
    let held = jobs
        .permits
        .acquire_many((CONCURRENCY - 1) as u32)
        .await
        .unwrap();
    let start = |library: &str, items| {
        jobs.start_library_job(
            scraper.clone(),
            library.into(),
            items,
            Default::default(),
            None,
        )
    };
    let large = start("large", vec![first, second, third])
        .unwrap()
        .summary
        .id;
    let wait_for_reservations = |used| {
        let jobs = &jobs;
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                while RESULT_CAPACITY - jobs.results.available_permits() < used {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap()
        }
    };
    // Park the large job's first item and wait until its next item has queued.
    wait_for_reservations(2).await;
    assert!(matches!(
        start("large", vec![]),
        Err(JobStartError::Conflict)
    ));
    let small = start("small", vec!["removed".into()]).unwrap().summary.id;
    wait_for_reservations(3).await;
    // The large job queued first, so let its second item go and prevent a
    // third large item from jumping ahead of the small library.
    drop(first_lock);
    drop(second_lock);
    wait_until(&jobs, &small, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Completed)
    })
    .await;
    drop(third_lock);
    wait_until(&jobs, &large, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Completed)
    })
    .await;
    drop(held);
}

#[tokio::test]
async fn slow_progress_writes_allow_bounded_refill_before_acknowledgement() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("arcadock.db")).unwrap();
    let catalog = Arc::new(RwLock::new(catalog::empty_from_config(&[], dir.path())));
    let scraper = Arc::new(ScraperManager::new(
        dir.path().into(),
        catalog,
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let jobs = Arc::new(ScrapeJobManager::load(db.clone()).unwrap());
    let held = jobs.results.acquire().await.unwrap();
    let accepted = RESULT_CAPACITY - 1;
    let reservation = jobs.results.acquire_many(accepted as u32).await.unwrap();
    let id = jobs
        .start_library_job(
            scraper,
            "pc".into(),
            (0..RESULT_CAPACITY * 2)
                .map(|index| index.to_string())
                .collect(),
            Default::default(),
            None,
        )
        .unwrap()
        .summary
        .id;
    wait_until(&jobs, &id, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Running)
    })
    .await;
    let writes = JOB_WRITES.acquire().await.unwrap();
    drop(reservation);
    tokio::time::timeout(Duration::from_secs(5), async {
        while jobs.results.available_permits() != 0
            || jobs.permits.available_permits() != CONCURRENCY
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(jobs.get_job(&id).unwrap().summary.processed, 0);
    assert_eq!(db.get_job(&id).unwrap().unwrap().processed, 0);
    jobs.cancel_job(&id).unwrap();
    drop(writes);
    let cancelled = wait_until(&jobs, &id, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Cancelled)
    })
    .await;
    // Only a batch that started committing before cancellation may be persisted.
    assert!(cancelled.summary.processed <= PROGRESS_BATCH_SIZE);
    assert_eq!(
        db.list_job_items(&id).unwrap().len(),
        cancelled.summary.processed
    );
    drop(held);
    assert_eq!(jobs.results.available_permits(), RESULT_CAPACITY);
}

#[tokio::test]
async fn cancellation_keeps_processed_items_and_leaves_waiting_items_unscheduled() {
    use crate::config::{LibraryConfig, ScanConfig, ScanMode};
    let dir = tempfile::tempdir().unwrap();
    let sources = dir.path().join("games");
    std::fs::create_dir_all(sources.join("Locked")).unwrap();
    let data = dir.path().join("data");
    let library = LibraryConfig {
        content_type: Default::default(),
        platform: None,
        slug: None,
        id: "library".into(),
        name: "Library".into(),
        paths: vec![sources],
        scan: ScanConfig {
            mode: ScanMode::Flat,
            ..Default::default()
        },
        scraper: ScraperConfig::default(),
    };
    let catalog = catalog::scan(&[library], &data);
    let locked_item = catalog.games[0].id.clone();
    let path = data.join("arcadock.db");
    let db = Db::open(&path).unwrap();
    let scraper = Arc::new(ScraperManager::new(
        data,
        Arc::new(RwLock::new(catalog)),
        db.clone(),
        Default::default(),
        Default::default(),
    ));
    let item_guard = scraper.lock_item(&locked_item).await;
    let jobs = Arc::new(ScrapeJobManager::load(db).unwrap());
    let permit = jobs
        .permits
        .acquire_many((CONCURRENCY - 1) as u32)
        .await
        .unwrap();
    let results = jobs
        .results
        .acquire_many(RESULT_CAPACITY as u32)
        .await
        .unwrap();
    let job = jobs
        .start_library_job(
            scraper,
            "library".into(),
            vec![
                "removed".into(),
                locked_item,
                "waiting".into(),
                "unscheduled".into(),
            ],
            ScraperConfig::default(),
            None,
        )
        .unwrap();
    let id = job.summary.id;
    wait_until(&jobs, &id, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Running)
    })
    .await;
    assert_eq!(jobs.permits.available_permits(), 1);
    assert_eq!(jobs.get_job(&id).unwrap().summary.processed, 0);
    drop(results);
    let before = wait_until(&jobs, &id, |job| job.summary.processed == 1).await;
    assert_eq!(before.items[0].item_id, "removed");
    jobs.cancel_job(&id).unwrap();
    drop(item_guard);
    let after = wait_until(&jobs, &id, |job| {
        matches!(job.summary.status, ScrapeJobStatus::Cancelled)
    })
    .await;
    assert_eq!(after.items[0].item_id, "removed");
    assert!(matches!(after.items[0].status, ScrapeItemStatus::Skipped));
    assert!(after
        .items
        .iter()
        .all(|item| !matches!(item.item_id.as_str(), "waiting" | "unscheduled")));
    drop(permit);
    drop(jobs);
    let reloaded = ScrapeJobManager::load(Db::open(&path).unwrap()).unwrap();
    let persisted = reloaded.get_job(&id).unwrap();
    assert!(matches!(
        persisted.summary.status,
        ScrapeJobStatus::Cancelled
    ));
    assert_eq!(persisted.summary.processed, persisted.items.len());
    assert_eq!(persisted.items[0].item_id, "removed");
}
