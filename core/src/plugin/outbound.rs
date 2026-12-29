use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use tokio::time::{sleep, timeout_at, Instant};
use url::{Origin, Url};

#[derive(Default)]
pub(super) struct OutboundLimits(Mutex<HashMap<Origin, Arc<OriginLimit>>>);

impl OutboundLimits {
    pub(super) fn for_url(&self, url: &Url) -> Arc<OriginLimit> {
        let mut origins = self.0.lock().expect("outbound limits poisoned");
        origins
            .entry(url.origin())
            .or_insert_with(|| {
                let (capacity, window, in_flight) = match url.host_str() {
                    Some("api.vndb.org") => (200, Duration::from_secs(300), 2),
                    Some("api.screenscraper.fr") => (1, Duration::from_secs(1), 1),
                    _ => (4, Duration::from_secs(1), 4),
                };
                Arc::new(OriginLimit {
                    capacity,
                    window,
                    in_flight: Semaphore::new(in_flight),
                    cooldown_changed: Notify::new(),
                    state: Mutex::default(),
                })
            })
            .clone()
    }
}

pub(super) struct OriginLimit {
    capacity: usize,
    window: Duration,
    in_flight: Semaphore,
    cooldown_changed: Notify,
    state: Mutex<OriginState>,
}

#[derive(Default)]
struct OriginState {
    sent: VecDeque<Instant>,
    // Store the delay separately so even a Retry-After beyond Instant's range is honored.
    cooldown: Option<(Instant, Duration)>,
}

#[derive(Debug, Default)]
pub(super) struct OutboundWait {
    pub(super) rate: Duration,
    pub(super) cooldown: Duration,
    pub(super) in_flight: Duration,
}

impl OriginLimit {
    #[cfg(test)]
    pub(super) fn available_permits(&self) -> usize {
        self.in_flight.available_permits()
    }

    pub(super) fn cool_down(&self, delay: Duration) {
        let mut state = self.state.lock().expect("origin state poisoned");
        let now = Instant::now();
        if delay > state.cooldown_left(now) {
            state.cooldown = Some((now, delay));
            self.cooldown_changed.notify_waiters();
        }
    }

    pub(super) async fn acquire(
        &self,
        deadline: Instant,
        waits: &mut OutboundWait,
    ) -> Option<SemaphorePermit<'_>> {
        loop {
            let cooldown_changed = self.cooldown_changed.notified();
            tokio::pin!(cooldown_changed);
            cooldown_changed.as_mut().enable();
            let (delay, cooling_down) = {
                let mut state = self.state.lock().expect("origin state poisoned");
                state.delay(Instant::now(), self.capacity, self.window)
            };
            if !delay.is_zero() {
                let start = Instant::now();
                if delay >= deadline.saturating_duration_since(start) {
                    return None;
                }
                tokio::select! {
                    _ = sleep(delay) => {}
                    _ = &mut cooldown_changed => {}
                }
                if cooling_down {
                    waits.cooldown += start.elapsed();
                } else {
                    waits.rate += start.elapsed();
                }
                continue;
            }

            let start = Instant::now();
            let permit = tokio::select! {
                _ = &mut cooldown_changed => None,
                result = timeout_at(deadline, self.in_flight.acquire()) => {
                    Some(result.ok()?.expect("origin semaphore open"))
                }
            };
            waits.in_flight += start.elapsed();
            let Some(permit) = permit else { continue };
            let mut state = self.state.lock().expect("origin state poisoned");
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            // Another caller may have used the last token or published a 429 while we queued.
            if state.delay(now, self.capacity, self.window).0.is_zero() {
                state.sent.push_back(now);
                return Some(permit);
            }
        }
    }
}

impl OriginState {
    fn cooldown_left(&self, now: Instant) -> Duration {
        self.cooldown.map_or(Duration::ZERO, |(received, delay)| {
            delay.saturating_sub(now - received)
        })
    }

    fn delay(&mut self, now: Instant, capacity: usize, window: Duration) -> (Duration, bool) {
        while self.sent.front().is_some_and(|sent| now - *sent >= window) {
            self.sent.pop_front();
        }
        let rate = if self.sent.len() == capacity {
            window - (now - self.sent[0])
        } else {
            Duration::ZERO
        };
        let cooldown = self.cooldown_left(now);
        (rate.max(cooldown), cooldown > rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cooldown_wakes_requests_already_queued_for_a_permit() {
        let limits = OutboundLimits::default();
        let origin = limits.for_url(&Url::parse("https://example.com").unwrap());
        let all_permits = origin.in_flight.acquire_many(4).await.unwrap();
        let mut waits = OutboundWait::default();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut queued = std::pin::pin!(origin.acquire(deadline, &mut waits));
        assert!(
            timeout_at(Instant::now() + Duration::from_millis(20), &mut queued)
                .await
                .is_err()
        );
        origin.cool_down(Duration::from_secs(4));
        assert!(
            timeout_at(Instant::now() + Duration::from_millis(250), queued)
                .await
                .expect("cooldown wakes the queued request")
                .is_none()
        );
        drop(all_permits);
    }

    #[test]
    fn screenscraper_allows_one_request_per_second_and_one_in_flight() {
        let limits = OutboundLimits::default();
        let origin = limits.for_url(&Url::parse("https://api.screenscraper.fr/api2").unwrap());
        assert_eq!(origin.capacity, 1);
        assert_eq!(origin.window, Duration::from_secs(1));
        assert_eq!(origin.available_permits(), 1);
    }

    #[test]
    fn vndb_allows_two_hundred_requests_in_any_five_minute_window() {
        let limits = OutboundLimits::default();
        let origin = limits.for_url(&Url::parse("https://api.vndb.org/kana/vn").unwrap());
        assert_eq!(origin.capacity, 200);
        assert_eq!(origin.window, Duration::from_secs(300));
        let now = Instant::now();
        let mut state = origin.state.lock().unwrap();
        for _ in 0..200 {
            assert!(state.delay(now, origin.capacity, origin.window).0.is_zero());
            state.sent.push_back(now);
        }
        assert_eq!(
            state
                .delay(
                    now + Duration::from_secs(299),
                    origin.capacity,
                    origin.window
                )
                .0,
            Duration::from_secs(1)
        );
        assert!(state
            .delay(now + origin.window, origin.capacity, origin.window)
            .0
            .is_zero());
    }
}
