use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::catalog::Catalog;
use crate::config::{ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError, StoredJob, StoredJobItem, JOB_HISTORY_LIMIT};

use crate::util::format_utc;

use super::{run_local, AutoScrapeStatus, ScraperManager};

const CONCURRENCY: usize = 2;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrapeJobStatus {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrapeItemStatus {
    Succeeded,
    Skipped,
    Unmatched,
    Failed,
}

#[derive(Clone, Serialize)]
pub struct ScrapeJobItem {
    pub item_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_title: Option<String>,
    pub status: ScrapeItemStatus,
    pub warnings: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct ScrapeJobSummary {
    pub id: String,
    pub library_id: String,
    pub status: ScrapeJobStatus,
    pub created_at: String,
    pub total: usize,
    pub processed: usize,
}

#[derive(Clone, Serialize)]
pub struct ScrapeJobSnapshot {
    #[serde(flatten)]
    pub summary: ScrapeJobSummary,
    pub items: Vec<ScrapeJobItem>,
}

#[derive(Debug)]
pub enum JobStartError {
    Conflict,
    Storage(DbError),
}

impl ScrapeJobSnapshot {
    pub fn with_item_titles(mut self, catalog: &Catalog) -> Self {
        for item in &mut self.items {
            item.item_title = Some(
                catalog
                    .get_game(&item.item_id)
                    .map_or("已移除的游戏", |game| game.title.as_str())
                    .to_owned(),
            );
        }
        self
    }
}

impl ScrapeJobStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

impl ScrapeItemStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Skipped => "skipped",
            Self::Unmatched => "unmatched",
            Self::Failed => "failed",
        }
    }
}

struct ActiveJob {
    snapshot: ScrapeJobSnapshot,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct Jobs {
    sequence: u64,
    active: BTreeMap<String, ActiveJob>,
    history: BTreeMap<String, ScrapeJobSnapshot>,
}

pub struct ScrapeJobManager {
    db: Db,
    jobs: Mutex<Jobs>,
    permits: Semaphore,
}

impl ScrapeJobManager {
    pub fn load(db: Db) -> Result<Self, DbError> {
        db.fail_interrupted_jobs(&format_utc(SystemTime::now()))?;
        db.prune_job_history()?;
        let mut jobs = Jobs::default();
        for row in db.recent_jobs(None, JOB_HISTORY_LIMIT)? {
            if row.job_type != "scrape" {
                continue;
            }
            if let Some(sequence) = row
                .id
                .strip_prefix("scrape-")
                .and_then(|id| u64::from_str_radix(id, 16).ok())
            {
                jobs.sequence = jobs.sequence.max(sequence);
            }
            let items = db
                .list_job_items(&row.id)?
                .into_iter()
                .map(|item| {
                    Ok(ScrapeJobItem {
                        item_id: item.item_id,
                        item_title: None,
                        status: Db::decode_job_status(&item.status)?,
                        warnings: item.warnings,
                    })
                })
                .collect::<Result<_, DbError>>()?;
            let summary = ScrapeJobSummary {
                id: row.id.clone(),
                library_id: row.library_id,
                status: Db::decode_job_status(&row.status)?,
                created_at: row.created_at,
                total: row.total as usize,
                processed: row.processed as usize,
            };
            jobs.history
                .insert(row.id, ScrapeJobSnapshot { summary, items });
        }
        Ok(Self {
            db,
            jobs: Mutex::new(jobs),
            permits: Semaphore::new(CONCURRENCY),
        })
    }

    pub fn start_library_scrape_with_mode(
        self: &Arc<Self>,
        scraper: &Arc<ScraperManager>,
        library_id: &str,
        config: &ScraperConfig,
        mode: ScrapeMode,
        missing_only: bool,
    ) -> Result<Option<ScrapeJobSnapshot>, JobStartError> {
        if !config.enabled {
            return Ok(None);
        }
        // Scans in tests without a mock must never reach a real provider.
        #[cfg(test)]
        if scraper.mock.lock().unwrap().is_none() {
            return Ok(None);
        }

        // Keep the catalog stable until the job is registered or rejected as active.
        let catalog = scraper
            .catalog
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let item_ids: Vec<_> = catalog
            .games
            .iter()
            .filter(|game| game.library_id == library_id && (!missing_only || !game.has_metadata))
            .map(|game| game.id.clone())
            .collect();
        if item_ids.is_empty() {
            return Ok(None);
        }
        self.start_library_job(
            scraper.clone(),
            library_id.into(),
            item_ids,
            config.clone(),
            Some(mode),
        )
        .map(Some)
    }

    pub fn start_library_job(
        self: &Arc<Self>,
        scraper: Arc<ScraperManager>,
        library_id: String,
        item_ids: Vec<String>,
        config: ScraperConfig,
        mode: Option<ScrapeMode>,
    ) -> Result<ScrapeJobSnapshot, JobStartError> {
        let (cancel, cancelled) = watch::channel(false);
        let snapshot = {
            let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
            if jobs
                .active
                .values()
                .any(|job| job.snapshot.summary.library_id == library_id)
            {
                return Err(JobStartError::Conflict);
            }
            jobs.sequence += 1;
            let id = format!("scrape-{:016x}", jobs.sequence);
            let snapshot = ScrapeJobSnapshot {
                summary: ScrapeJobSummary {
                    id: id.clone(),
                    library_id,
                    status: ScrapeJobStatus::Queued,
                    created_at: format_utc(SystemTime::now()),
                    total: item_ids.len(),
                    processed: 0,
                },
                items: Vec::new(),
            };
            self.db
                .create_job(&StoredJob {
                    id: id.clone(),
                    job_type: "scrape".into(),
                    library_id: snapshot.summary.library_id.clone(),
                    status: snapshot.summary.status.as_str().into(),
                    total: snapshot.summary.total as u64,
                    processed: 0,
                    created_at: snapshot.summary.created_at.clone(),
                    finished_at: None,
                })
                .map_err(JobStartError::Storage)?;
            jobs.active.insert(
                id,
                ActiveJob {
                    snapshot: snapshot.clone(),
                    cancel,
                },
            );
            snapshot
        };
        let manager = self.clone();
        let id = snapshot.summary.id.clone();
        tokio::spawn(async move {
            if let Err(error) = manager
                .run_job(
                    id.clone(),
                    scraper,
                    item_ids,
                    Arc::new(config),
                    mode,
                    cancelled,
                )
                .await
            {
                tracing::error!(job_id = %id, %error, "could not persist scrape job state");
            }
        });
        Ok(snapshot)
    }

    pub fn list_jobs(&self) -> Vec<ScrapeJobSummary> {
        let jobs = self.jobs.lock().expect("scrape jobs poisoned");
        let mut summaries: Vec<_> = jobs
            .active
            .values()
            .map(|job| &job.snapshot)
            .chain(jobs.history.values())
            .map(|job| job.summary.clone())
            .collect();
        summaries.sort_unstable_by(|left, right| right.id.cmp(&left.id));
        summaries
    }

    pub fn get_job(&self, id: &str) -> Option<ScrapeJobSnapshot> {
        let jobs = self.jobs.lock().expect("scrape jobs poisoned");
        jobs.active
            .get(id)
            .map(|job| &job.snapshot)
            .or_else(|| jobs.history.get(id))
            .cloned()
    }

    pub fn cancel_job(&self, id: &str) -> Option<ScrapeJobSnapshot> {
        let jobs = self.jobs.lock().expect("scrape jobs poisoned");
        if let Some(job) = jobs.active.get(id) {
            job.cancel.send_replace(true);
            return Some(job.snapshot.clone());
        }
        jobs.history.get(id).cloned()
    }

    async fn run_job(
        self: Arc<Self>,
        id: String,
        scraper: Arc<ScraperManager>,
        item_ids: Vec<String>,
        config: Arc<ScraperConfig>,
        mode: Option<ScrapeMode>,
        cancelled: watch::Receiver<bool>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let started = Instant::now();
        let log_id = id.clone();
        self.persist(&id, |db, job| {
            let status = ScrapeJobStatus::Running;
            db.update_job(
                &job.summary.id,
                status.as_str(),
                job.summary.total as u64,
                0,
                None,
            )?;
            job.summary.status = status;
            Ok(())
        })
        .await?;
        let mut pending = item_ids.into_iter();
        let mut workers = JoinSet::new();
        let mut failed = false;
        loop {
            while workers.len() < CONCURRENCY && !*cancelled.borrow() && !failed {
                let Some(item_id) = pending.next() else { break };
                let manager = self.clone();
                let scraper = scraper.clone();
                let config = config.clone();
                let mut cancelled = cancelled.clone();
                workers.spawn(async move {
                    let _permit = tokio::select! {
                        biased;
                        _ = cancelled.wait_for(|requested| *requested) => return Ok(None),
                        permit = manager.permits.acquire() => permit.expect("scrape semaphore open"),
                    };
                    run_local(move || scrape_item(scraper, item_id, config, mode, cancelled)).await
                });
            }
            let Some(result) = workers.join_next().await else {
                break;
            };
            match result {
                Ok(Ok(Some(item))) => {
                    if let Err(error) = self
                        .persist(&id, move |db, job| {
                            db.record_job_item(
                                &job.summary.id,
                                &StoredJobItem {
                                    item_id: item.item_id.clone(),
                                    status: item.status.as_str().into(),
                                    warnings: item.warnings.clone(),
                                },
                            )?;
                            job.items.push(item);
                            job.summary.processed = job.items.len();
                            Ok(())
                        })
                        .await
                    {
                        tracing::error!(job_id = %id, %error, "could not persist scrape job item");
                        failed = true;
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(_)) | Err(_) => failed = true,
            }
        }

        tokio::task::spawn_blocking(move || -> Result<(), DbError> {
            let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
            let status = if *cancelled.borrow() {
                ScrapeJobStatus::Cancelled
            } else if failed {
                ScrapeJobStatus::Failed
            } else {
                ScrapeJobStatus::Completed
            };
            let mut job = jobs.active.remove(&id).expect("active job exists").snapshot;
            let pruned = self.db.finish_job(
                &id,
                status.as_str(),
                job.summary.total as u64,
                job.summary.processed as u64,
                &format_utc(SystemTime::now()),
            )?;
            job.summary.status = status;
            jobs.history.insert(id, job);
            for id in pruned {
                jobs.history.remove(&id);
            }
            Ok(())
        })
        .await??;
        tracing::debug!(job_id = %log_id, elapsed_ms = started.elapsed().as_millis(),
            "scrape job summary");
        Ok(())
    }

    async fn persist(
        self: &Arc<Self>,
        id: &str,
        update: impl FnOnce(&Db, &mut ScrapeJobSnapshot) -> Result<(), DbError> + Send + 'static,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let manager = self.clone();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let mut jobs = manager.jobs.lock().expect("scrape jobs poisoned");
            let lock_wait = started.elapsed();
            let commit_started = Instant::now();
            let snapshot = &mut jobs
                .active
                .get_mut(&id)
                .expect("active job exists")
                .snapshot;
            let result = update(&manager.db, snapshot);
            drop(jobs);
            tracing::debug!(job_id = %id, lock_wait_ms = lock_wait.as_millis(),
                elapsed_ms = commit_started.elapsed().as_millis(), "scrape job progress commit");
            result
        })
        .await??;
        Ok(())
    }
}

async fn scrape_item(
    scraper: Arc<ScraperManager>,
    item_id: String,
    config: Arc<ScraperConfig>,
    mode: Option<ScrapeMode>,
    cancelled: watch::Receiver<bool>,
) -> Option<ScrapeJobItem> {
    if *cancelled.borrow() {
        return None;
    }
    if scraper.game(&item_id).is_err() {
        return Some(ScrapeJobItem {
            item_id,
            item_title: None,
            status: ScrapeItemStatus::Skipped,
            warnings: Vec::new(),
        });
    }
    let (status, warnings) = match scraper
        .auto_scrape_game(&item_id, &config, None, mode)
        .await
    {
        Ok(result) => {
            let status = match result.status {
                AutoScrapeStatus::Succeeded => ScrapeItemStatus::Succeeded,
                AutoScrapeStatus::Unmatched => ScrapeItemStatus::Unmatched,
                AutoScrapeStatus::Failed => ScrapeItemStatus::Failed,
            };
            let mut warnings = result.warnings;
            warnings.extend(
                result
                    .applied
                    .into_iter()
                    .flat_map(|(_, _, applied)| applied.warnings),
            );
            (status, warnings)
        }
        Err(error) => (ScrapeItemStatus::Failed, vec![error.message]),
    };
    Some(ScrapeJobItem {
        item_id,
        item_title: None,
        status,
        warnings,
    })
}

#[cfg(test)]
mod tests {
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
                total: 2,
                processed: 0,
                created_at: format_utc(SystemTime::now()),
                finished_at: None,
            })
            .unwrap();
            if status == "running" {
                db.record_job_item(
                    &id,
                    &StoredJobItem {
                        item_id: "game".into(),
                        status: "succeeded".into(),
                        warnings: vec!["warning".into()],
                    },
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
        assert_eq!(running.summary.processed, 1);
        assert_eq!(running.items[0].item_id, "game");
        assert_eq!(running.items[0].warnings, ["warning"]);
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
        tokio::time::timeout(Duration::from_secs(5), async {
            while jobs.get_job(&first).is_some() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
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
    async fn cancellation_keeps_processed_items_and_leaves_waiting_items_unscheduled() {
        use crate::config::{LibraryConfig, ScanConfig, ScanMode};
        let dir = tempfile::tempdir().unwrap();
        let sources = dir.path().join("games");
        std::fs::create_dir_all(sources.join("Locked")).unwrap();
        let data = dir.path().join("data");
        let library = LibraryConfig {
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
        let permit = jobs.permits.acquire().await.unwrap();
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
}
