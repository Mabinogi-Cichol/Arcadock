use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};

use crate::catalog::Catalog;
use crate::config::{ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError, StoredJob, StoredJobItem, JOB_HISTORY_LIMIT};

use crate::util::format_utc;

use super::scrape::{VndbBatch, VNDB_PAGE_SIZE};
use super::{run_blocking, run_local, AutoScrapeStatus, ScraperManager};

const CONCURRENCY: usize = 8;
const RESULT_CAPACITY: usize = 2 * CONCURRENCY;
const PROGRESS_BATCH_SIZE: usize = 8;
const PROGRESS_BATCH_WINDOW: Duration = Duration::from_millis(75);
static JOB_WRITES: Semaphore = Semaphore::const_new(1);

type PendingResult = (
    OwnedSemaphorePermit,
    Result<Option<ScrapeJobItem>, tokio::task::JoinError>,
);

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
    permits: Arc<Semaphore>,
    results: Arc<Semaphore>,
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
            permits: Arc::new(Semaphore::new(CONCURRENCY)),
            results: Arc::new(Semaphore::new(RESULT_CAPACITY)),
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
        let total = item_ids.len() as u64;
        let running = self
            .write_job(&id, move |db, id| {
                db.update_job(id, ScrapeJobStatus::Running.as_str(), total, 0, None)
            })
            .await;
        let mut failed = running.is_err();
        if let Err(error) = running {
            tracing::error!(job_id = %id, %error, "could not start scrape job");
        } else {
            self.jobs
                .lock()
                .expect("scrape jobs poisoned")
                .active
                .get_mut(&id)
                .expect("active job exists")
                .snapshot
                .summary
                .status = ScrapeJobStatus::Running;

            // Each sender carries a reservation through execution, queueing and DB acknowledgement.
            let (send, receive) = mpsc::channel(RESULT_CAPACITY);
            let (stop, mut stopped) = watch::channel(false);
            let dispatch = async {
                let mut cancelled = cancelled.clone();
                let mut batch = None;
                for (index, item_id) in item_ids.iter().cloned().enumerate() {
                    if index % VNDB_PAGE_SIZE == 0 {
                        let end = (index + VNDB_PAGE_SIZE).min(item_ids.len());
                        batch = if let Some((batch, runtime, ctx)) =
                            scraper.plan_vndb_batch(&config, &item_ids[index..end])
                        {
                            let worker = tokio::select! {
                                biased;
                                _ = cancelled.wait_for(|requested| *requested) => break,
                                _ = stopped.wait_for(|failed| *failed) => break,
                                worker = self.permits.acquire() => worker.expect("scrape semaphore open"),
                            };
                            let mut batch_cancelled = cancelled.clone();
                            let mut batch_stopped = stopped.clone();
                            let fetched = run_local(move || async move {
                                tokio::select! {
                                    biased;
                                    _ = batch_cancelled.wait_for(|requested| *requested) => None,
                                    _ = batch_stopped.wait_for(|failed| *failed) => None,
                                    batch = batch.fetch(runtime, ctx) => Some(Arc::new(batch)),
                                }
                            })
                            .await;
                            drop(worker);
                            fetched.ok().flatten()
                        } else {
                            None
                        };
                    }
                    // One waiter per job in each FIFO, so a large library cannot queue its
                    // entire batch ahead of other libraries.
                    let admission = async {
                        let result = self
                            .results
                            .clone()
                            .acquire_owned()
                            .await
                            .expect("result semaphore open");
                        let worker = self
                            .permits
                            .clone()
                            .acquire_owned()
                            .await
                            .expect("scrape semaphore open");
                        (result, worker)
                    };
                    let (reservation, worker) = tokio::select! {
                        biased;
                        _ = cancelled.wait_for(|requested| *requested) => break,
                        _ = stopped.wait_for(|failed| *failed) => break,
                        admitted = admission => admitted,
                    };
                    let scraper = scraper.clone();
                    let config = config.clone();
                    let cancelled = cancelled.clone();
                    let send = send.clone();
                    let batch = batch.clone();
                    tokio::spawn(async move {
                        let item = run_local(move || {
                            scrape_item(scraper, item_id, config, mode, cancelled, batch)
                        })
                        .await;
                        drop(worker);
                        let _ = send.send((reservation, item)).await;
                    });
                }
                drop(send);
            };
            let persist = self.persist_results(&id, receive, cancelled.clone(), stop);
            (_, failed) = tokio::join!(dispatch, persist);
        }

        run_blocking(&JOB_WRITES, move || -> Result<(), DbError> {
            let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
            let status = if failed {
                ScrapeJobStatus::Failed
            } else if *cancelled.borrow() {
                ScrapeJobStatus::Cancelled
            } else {
                ScrapeJobStatus::Completed
            };
            let mut job = jobs.active.remove(&id).expect("active job exists").snapshot;
            let finished_at = format_utc(SystemTime::now());
            let result = self.db.finish_job(
                &id,
                status.as_str(),
                job.summary.total as u64,
                job.summary.processed as u64,
                &finished_at,
            );
            job.summary.status = if result.is_ok() {
                status
            } else {
                ScrapeJobStatus::Failed
            };
            jobs.history.insert(id, job);
            for id in result? {
                jobs.history.remove(&id);
            }
            Ok(())
        })
        .await??;
        tracing::debug!(job_id = %log_id, elapsed_ms = started.elapsed().as_millis(),
            "scrape job summary");
        Ok(())
    }

    async fn persist_results(
        &self,
        id: &str,
        mut receive: mpsc::Receiver<PendingResult>,
        mut cancelled: watch::Receiver<bool>,
        stop: watch::Sender<bool>,
    ) -> bool {
        let mut failed = false;
        let mut items = Vec::with_capacity(PROGRESS_BATCH_SIZE);
        let mut reservations = Vec::with_capacity(PROGRESS_BATCH_SIZE);
        while let Some(first) = receive.recv().await {
            let deadline = tokio::time::Instant::now() + PROGRESS_BATCH_WINDOW;
            let mut next = Some(first);
            while let Some((reservation, result)) = next {
                match result {
                    Ok(Some(item)) => {
                        items.push(item);
                        reservations.push(reservation);
                        if items.len() == PROGRESS_BATCH_SIZE {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::error!(job_id = %id, %error, "scrape item worker failed");
                        failed = true;
                        stop.send_replace(true);
                        break;
                    }
                }
                next = match receive.try_recv() {
                    Ok(ready) => Some(ready),
                    Err(mpsc::error::TryRecvError::Empty) if !failed && !*cancelled.borrow() => {
                        tokio::select! {
                            biased;
                            _ = cancelled.wait_for(|requested| *requested) => None,
                            _ = tokio::time::sleep_until(deadline) => None,
                            next = receive.recv() => next,
                        }
                    }
                    Err(_) => None,
                };
            }
            if items.is_empty() {
                continue;
            }
            let stored: Vec<_> = items
                .iter()
                .map(|item| StoredJobItem {
                    item_id: item.item_id.clone(),
                    status: item.status.as_str().into(),
                    warnings: item.warnings.clone(),
                })
                .collect();
            match self
                .write_job(id, move |db, id| match stored.as_slice() {
                    [item] => db.record_job_item(id, item),
                    items => db.record_job_items(id, items),
                })
                .await
            {
                Ok(()) => {
                    let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
                    let snapshot =
                        &mut jobs.active.get_mut(id).expect("active job exists").snapshot;
                    snapshot.items.append(&mut items);
                    snapshot.summary.processed = snapshot.items.len();
                }
                Err(error) => {
                    tracing::error!(job_id = %id, %error, "could not persist scrape job items");
                    failed = true;
                    stop.send_replace(true);
                    items.clear();
                }
            }
            reservations.clear();
        }
        failed
    }

    async fn write_job(
        &self,
        id: &str,
        update: impl FnOnce(&Db, &str) -> Result<(), DbError> + Send + 'static,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let db = self.db.clone();
        let id = id.to_owned();
        let started = Instant::now();
        run_blocking(&JOB_WRITES, move || {
            let commit_started = Instant::now();
            let result = update(&db, &id);
            tracing::debug!(job_id = %id, lock_wait_ms = commit_started.duration_since(started).as_millis(),
                elapsed_ms = commit_started.elapsed().as_millis(), "scrape job progress commit");
            result
        }).await??;
        Ok(())
    }
}

async fn scrape_item(
    scraper: Arc<ScraperManager>,
    item_id: String,
    config: Arc<ScraperConfig>,
    mode: Option<ScrapeMode>,
    cancelled: watch::Receiver<bool>,
    batch: Option<Arc<VndbBatch>>,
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
        .auto_scrape_with_batch(&item_id, &config, None, mode, batch.as_deref())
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
        let failed =
            |job: &ScrapeJobSnapshot| matches!(job.summary.status, ScrapeJobStatus::Failed);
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
            let (_, failed) =
                tokio::join!(feed, jobs.persist_results(id, receive, cancelled, stop));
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
        assert_eq!(cancelled.summary.processed, accepted);
        assert_eq!(db.list_job_items(&id).unwrap().len(), accepted);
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
}
