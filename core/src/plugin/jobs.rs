use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

use crate::catalog::format_utc;
use crate::config::{ScrapeMode, ScraperConfig};

use super::{run_local, AutoScrapeStatus, ScraperManager};

const CONCURRENCY: usize = 2;
const HISTORY_LIMIT: usize = 20;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrapeJobStatus {
    Queued,
    Running,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Serialize)]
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
pub struct LibraryJobConflict;

struct ActiveJob {
    snapshot: ScrapeJobSnapshot,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct Jobs {
    sequence: u64,
    active: BTreeMap<String, ActiveJob>,
    history: VecDeque<ScrapeJobSnapshot>,
}

pub struct ScrapeJobManager {
    jobs: Mutex<Jobs>,
    permits: Semaphore,
}

impl Default for ScrapeJobManager {
    fn default() -> Self {
        Self {
            jobs: Mutex::default(),
            permits: Semaphore::new(CONCURRENCY),
        }
    }
}

impl ScrapeJobManager {
    pub fn start_library_scrape_with_mode(
        self: &Arc<Self>,
        scraper: &Arc<ScraperManager>,
        library_id: &str,
        config: &ScraperConfig,
        mode: ScrapeMode,
        missing_only: bool,
    ) -> Result<Option<ScrapeJobSnapshot>, LibraryJobConflict> {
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

    pub fn start_auto_scrape_if_needed(
        self: &Arc<Self>,
        scraper: &Arc<ScraperManager>,
        library_id: &str,
        config: &ScraperConfig,
        missing_only: bool,
    ) -> Option<ScrapeJobSnapshot> {
        self.start_library_scrape_with_mode(
            scraper,
            library_id,
            config,
            ScrapeMode::FillMissing,
            missing_only,
        )
        .ok()
        .flatten()
    }

    pub fn start_library_job(
        self: &Arc<Self>,
        scraper: Arc<ScraperManager>,
        library_id: String,
        item_ids: Vec<String>,
        config: ScraperConfig,
        mode: Option<ScrapeMode>,
    ) -> Result<ScrapeJobSnapshot, LibraryJobConflict> {
        let (cancel, cancelled) = watch::channel(false);
        let snapshot = {
            let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
            if jobs
                .active
                .values()
                .any(|job| job.snapshot.summary.library_id == library_id)
            {
                return Err(LibraryJobConflict);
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
            manager
                .run_job(id, scraper, item_ids, Arc::new(config), mode, cancelled)
                .await;
        });
        Ok(snapshot)
    }

    pub fn list_jobs(&self) -> Vec<ScrapeJobSummary> {
        let jobs = self.jobs.lock().expect("scrape jobs poisoned");
        let mut summaries: Vec<_> = jobs
            .active
            .values()
            .map(|job| &job.snapshot)
            .chain(&jobs.history)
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
            .or_else(|| jobs.history.iter().find(|job| job.summary.id == id))
            .cloned()
    }

    pub fn cancel_job(&self, id: &str) -> Option<ScrapeJobSnapshot> {
        let jobs = self.jobs.lock().expect("scrape jobs poisoned");
        if let Some(job) = jobs.active.get(id) {
            job.cancel.send_replace(true);
            return Some(job.snapshot.clone());
        }
        jobs.history
            .iter()
            .find(|job| job.summary.id == id)
            .cloned()
    }

    async fn run_job(
        self: Arc<Self>,
        id: String,
        scraper: Arc<ScraperManager>,
        item_ids: Vec<String>,
        config: Arc<ScraperConfig>,
        mode: Option<ScrapeMode>,
        cancelled: watch::Receiver<bool>,
    ) {
        self.jobs
            .lock()
            .expect("scrape jobs poisoned")
            .active
            .get_mut(&id)
            .expect("active job exists")
            .snapshot
            .summary
            .status = ScrapeJobStatus::Running;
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
                    let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
                    let job = &mut jobs
                        .active
                        .get_mut(&id)
                        .expect("active job exists")
                        .snapshot;
                    job.items.push(item);
                    job.summary.processed = job.items.len();
                }
                Ok(Ok(None)) => {}
                Ok(Err(_)) | Err(_) => failed = true,
            }
        }

        let mut jobs = self.jobs.lock().expect("scrape jobs poisoned");
        let mut job = jobs.active.remove(&id).expect("active job exists").snapshot;
        job.summary.status = if *cancelled.borrow() {
            ScrapeJobStatus::Cancelled
        } else if failed {
            ScrapeJobStatus::Failed
        } else {
            ScrapeJobStatus::Completed
        };
        jobs.history.push_back(job);
        if jobs.history.len() > HISTORY_LIMIT {
            jobs.history.pop_front();
        }
    }
}

async fn scrape_item(
    scraper: Arc<ScraperManager>,
    item_id: String,
    config: Arc<ScraperConfig>,
    mode: Option<ScrapeMode>,
    mut cancelled: watch::Receiver<bool>,
) -> Option<ScrapeJobItem> {
    if *cancelled.borrow() {
        return None;
    }
    if scraper.game(&item_id).is_err() {
        return Some(ScrapeJobItem {
            item_id,
            status: ScrapeItemStatus::Skipped,
            warnings: Vec::new(),
        });
    }
    for attempt in 0..=2 {
        let (status, transient, mut warnings) = match scraper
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
                (status, result.transient_status, warnings)
            }
            Err(error) => (
                ScrapeItemStatus::Failed,
                error.transient_status,
                vec!["scrape failed".into()],
            ),
        };
        if let Some(code) = transient {
            warnings.push(format!("upstream HTTP {code}"));
        }
        let item = ScrapeJobItem {
            item_id: item_id.clone(),
            status,
            warnings,
        };
        if transient.is_none() || attempt == 2 {
            return Some(item);
        }
        tokio::select! {
            biased;
            _ = cancelled.wait_for(|requested| *requested) => return Some(item),
            _ = tokio::time::sleep(Duration::from_millis(200 << attempt)) => {}
        }
    }
    unreachable!("the last attempt returns the result")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog;
    use std::sync::RwLock;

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
    async fn retains_twenty_terminal_jobs_and_keeps_active_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = Arc::new(RwLock::new(catalog::empty_from_config(&[], dir.path())));
        let scraper = Arc::new(ScraperManager::new(dir.path().into(), catalog));
        let jobs = Arc::new(ScrapeJobManager::default());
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
        for _ in 0..=HISTORY_LIMIT {
            let id = start("finished", Vec::new());
            wait_until(&jobs, &id, |job| {
                matches!(job.summary.status, ScrapeJobStatus::Completed)
            })
            .await;
            history.push(id);
        }
        assert!(jobs.get_job(&history[0]).is_none());
        assert!(jobs.get_job(&history[1]).is_some());
        assert_eq!(jobs.list_jobs().len(), HISTORY_LIMIT + 1);
        assert_eq!(jobs.list_jobs()[0].id, history[HISTORY_LIMIT]);
        assert!(jobs.list_jobs().iter().any(|job| job.id == active));
        jobs.cancel_job(&active).unwrap();
        let cancelled = wait_until(&jobs, &active, |job| {
            matches!(job.summary.status, ScrapeJobStatus::Cancelled)
        })
        .await;
        assert!(cancelled.items.is_empty());
        assert_eq!(jobs.list_jobs().len(), HISTORY_LIMIT);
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
        let scraper = Arc::new(ScraperManager::new(data, Arc::new(RwLock::new(catalog))));
        let item_guard = scraper.lock_item(&locked_item).await;
        let jobs = Arc::new(ScrapeJobManager::default());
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
    }
}
