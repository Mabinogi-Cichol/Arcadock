use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};

use crate::catalog::Catalog;
use crate::config::{ScrapeMode, ScraperConfig};
use crate::db::{Db, DbError, StoredJob, StoredJobItem, JOB_HISTORY_LIMIT};

use crate::util::format_utc;

use super::scrape::{ProviderBatch, PROVIDER_BATCH_SIZE};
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
                let mut batches: Arc<[ProviderBatch]> = Arc::default();
                for (index, item_id) in item_ids.iter().cloned().enumerate() {
                    if *cancelled.borrow() || *stopped.borrow() {
                        break;
                    }
                    if index % PROVIDER_BATCH_SIZE == 0 {
                        let end = (index + PROVIDER_BATCH_SIZE).min(item_ids.len());
                        let plans = scraper.plan_provider_batches(&config, &item_ids[index..end]);
                        batches = if plans.is_empty() {
                            Arc::default()
                        } else {
                            let worker = tokio::select! {
                                biased;
                                _ = cancelled.wait_for(|requested| *requested) => break,
                                _ = stopped.wait_for(|failed| *failed) => break,
                                worker = self.permits.acquire() => worker.expect("scrape semaphore open"),
                            };
                            let mut batch_cancelled = cancelled.clone();
                            let mut batch_stopped = stopped.clone();
                            let fetch = run_local(move || async move {
                                let fetch = async {
                                    let mut batches = Vec::with_capacity(plans.len());
                                    for (batch, runtime, ctx) in plans {
                                        batches.push(batch.fetch(runtime, ctx).await);
                                    }
                                    Arc::from(batches)
                                };
                                tokio::select! {
                                    biased;
                                    _ = batch_cancelled.wait_for(|requested| *requested) => Arc::default(),
                                    _ = batch_stopped.wait_for(|failed| *failed) => Arc::default(),
                                    batches = fetch => batches,
                                }
                            });
                            let fetched = tokio::select! {
                                biased;
                                _ = cancelled.wait_for(|requested| *requested) => break,
                                _ = stopped.wait_for(|failed| *failed) => break,
                                fetched = fetch => fetched,
                            };
                            drop(worker);
                            fetched.unwrap_or_default()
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
                    let mut cancelled = cancelled.clone();
                    let send = send.clone();
                    let batches = batches.clone();
                    tokio::spawn(async move {
                        if *cancelled.borrow() {
                            return;
                        }
                        let item_cancelled = cancelled.clone();
                        let work = run_local(move || {
                            scrape_item(scraper, item_id, config, mode, item_cancelled, batches)
                        });
                        let item = tokio::select! {
                            biased;
                            _ = cancelled.wait_for(|requested| *requested) => return,
                            item = work => item,
                        };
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
        loop {
            let first = tokio::select! {
                biased;
                _ = cancelled.wait_for(|requested| *requested) => break,
                next = receive.recv() => next,
            };
            let Some(first) = first else { break };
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
            if *cancelled.borrow() {
                break;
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
    mut cancelled: watch::Receiver<bool>,
    batches: Arc<[ProviderBatch]>,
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
    let signal = cancelled.clone();
    let result = tokio::select! {
        biased;
        _ = cancelled.wait_for(|requested| *requested) => return None,
        result = scraper.auto_scrape_with_batch(&item_id, &config, None, mode, &batches, Some(&signal)) => result,
    };
    let (status, warnings) = match result {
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
mod tests;
