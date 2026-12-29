use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;

use tokio::sync::{mpsc, oneshot, Semaphore};
use tokio::task::{JoinError, LocalSet};

type LocalOperation = Box<dyn FnOnce() + Send>;

struct LocalWorker {
    queue: mpsc::Sender<LocalOperation>,
    slots: Semaphore,
}

static LOCAL_WORKERS: LazyLock<[LocalWorker; 2]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        let (queue, mut pending) = mpsc::channel::<LocalOperation>(8);
        std::thread::Builder::new()
            .name(format!("scraper-local-{index}"))
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("create scraper runtime");
                LocalSet::new().block_on(&runtime, async move {
                    while let Some(start) = pending.recv().await {
                        start();
                        tokio::task::yield_now().await;
                    }
                });
            })
            .expect("start scraper thread");
        LocalWorker {
            queue,
            slots: Semaphore::new(8),
        }
    })
});

pub(in crate::plugin) async fn run_local<F, Fut, T>(operation: F) -> Result<T, JoinError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T>,
    T: Send + 'static,
{
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let index = NEXT.fetch_add(1, Ordering::Relaxed) % LOCAL_WORKERS.len();
    let worker = &LOCAL_WORKERS[index];
    let slot = worker.slots.acquire().await.expect("scraper worker open");
    let (send, receive) = oneshot::channel();
    let start: LocalOperation = Box::new(move || {
        if send.is_closed() {
            return;
        }
        let task = tokio::task::spawn_local(async move {
            let _slot = slot;
            operation().await
        });
        let _ = send.send(task);
    });
    worker
        .queue
        .send(start)
        .await
        .expect("scraper runtime open");
    receive
        .await
        .expect("scraper runtime dispatched task")
        .await
}
