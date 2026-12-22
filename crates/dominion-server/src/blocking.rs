//! Bounded admission to the blocking pool for HTTP and Arena MCP requests.
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use tokio::sync::{Notify, Semaphore};

const LIMIT: usize = 32;
static SLOTS: Semaphore = Semaphore::const_new(LIMIT);

pub(crate) async fn run<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let permit = SLOTS.acquire().await.expect("request semaphore stays open");
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
}

#[derive(Default)]
struct Ready(Notify);
impl Wake for Ready {
    fn wake(self: Arc<Self>) {
        self.0.notify_one();
    }
}

/// An MCP tool can read or mutate the hub on either side of a long async wait.
/// Poll its synchronous portions on the pool. A pending wait holds no slot or
/// thread. Notify retains a wake that races the end of the poll.
pub(crate) async fn drive<F>(work: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let ready = Arc::new(Ready::default());
    let mut work = Box::pin(work);
    loop {
        let waker = Waker::from(ready.clone());
        let (pending, result) = run(move || {
            let result = work.as_mut().poll(&mut Context::from_waker(&waker));
            (work, result)
        })
        .await
        .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
        match result {
            Poll::Ready(output) => return output,
            Poll::Pending => {
                work = pending;
                ready.0.notified().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn more_waiters_than_slots_can_all_resume() {
        let barrier = Arc::new(tokio::sync::Barrier::new(LIMIT + 1));
        let waits = (0..=LIMIT).map(|_| {
            let barrier = barrier.clone();
            drive(async move {
                tokio::task::yield_now().await;
                barrier.wait().await;
            })
        });
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            futures_util::future::join_all(waits),
        )
        .await
        .unwrap();
    }
}

#[cfg(test)]
pub(crate) mod cost {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    #[derive(Default, Clone, Copy)]
    pub struct Cost {
        pub lock: Duration,
        pub execute: Duration,
        pub serialize: Duration,
        pub sync: Duration,
    }

    thread_local! { static COST: Cell<Cost> = Cell::default(); }

    pub fn take() -> Cost {
        COST.take()
    }

    pub struct Timer(Instant, fn(&mut Cost) -> &mut Duration);
    impl Timer {
        pub fn start(field: fn(&mut Cost) -> &mut Duration) -> Self {
            Self(Instant::now(), field)
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            let mut cost = COST.get();
            *(self.1)(&mut cost) += self.0.elapsed();
            COST.set(cost);
        }
    }
}
