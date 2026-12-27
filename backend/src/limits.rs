//! Shared by all calls using the same provider and credential, across all pools.
//! The registry only holds one-way identifiers. A cancelled request returns its
//! token too, even if a concurrent 429 shrank the window while it was in flight.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::Instant,
};

pub fn setting(name: &str, fallback: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| (1..=64).contains(n))
        .unwrap_or(fallback)
}

type Registry = HashMap<[u8; 32], Arc<Gate>>;
static GATES: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);

pub fn gate(provider: &str, endpoint: &str, secret: &str) -> Arc<Gate> {
    let host = reqwest::Url::parse(endpoint)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let mut hash = Sha256::new();
    for field in [provider, &host, secret] {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    let mut gates = GATES.lock().unwrap();
    if gates.len() >= 256 {
        gates.retain(|_, g| {
            Arc::strong_count(g) > 1 || g.window.lock().unwrap().until > Instant::now()
        });
    }
    gates
        .entry(hash.finalize().into())
        .or_insert_with(|| {
            let max = if provider == "mineru" {
                setting("MINERU_CONCURRENCY", 2)
            } else {
                setting("PROVIDER_CONCURRENCY", 4)
            };
            Arc::new(Gate::new(max))
        })
        .clone()
}

struct Window {
    size: usize,
    /// Tokens to remove as currently occupied permits are returned.
    debt: usize,
    good: usize,
    backoffs: u32,
    until: Instant,
}
pub struct Gate {
    max: usize,
    tokens: Semaphore,
    sessions: Semaphore,
    window: Mutex<Window>,
}
pub struct Permit<'a> {
    gate: &'a Gate,
    token: Option<SemaphorePermit<'a>>,
}
impl Gate {
    fn new(max: usize) -> Self {
        Self {
            max,
            tokens: Semaphore::new(max),
            sessions: Semaphore::new(max),
            window: Mutex::new(Window {
                size: max,
                debt: 0,
                good: 0,
                backoffs: 0,
                until: Instant::now(),
            }),
        }
    }
    /// Bound long-running remote batches across papers as well as the
    /// individual HTTP calls (which separately observe the AIMD window).
    pub async fn session(&self) -> SemaphorePermit<'_> {
        self.sessions
            .acquire()
            .await
            .expect("permanent session gate")
    }
    pub async fn acquire(&self) -> Permit<'_> {
        let token = self
            .tokens
            .acquire()
            .await
            .expect("permanent provider gate");
        let p = Permit {
            gate: self,
            token: Some(token),
        };
        loop {
            let until = self.window.lock().unwrap().until;
            if until <= Instant::now() {
                return p;
            }
            tokio::time::sleep_until(until).await;
        }
    }
    fn congested(&self, retry_after: Option<u64>) {
        let mut w = self.window.lock().unwrap();
        let now = Instant::now();
        if now >= w.until {
            let next = (w.size / 2).max(1);
            let take = w.size - next;
            w.debt += take - self.tokens.forget_permits(take);
            w.size = next;
            w.good = 0;
            w.backoffs = (w.backoffs + 1).min(7);
            w.until = now + Duration::from_secs(1 << (w.backoffs - 1));
        }
        if let Some(seconds) = retry_after {
            w.until = w.until.max(now + Duration::from_secs(seconds.min(120)));
        }
    }
    fn healthy(&self) {
        let mut w = self.window.lock().unwrap();
        if w.until > Instant::now() {
            return;
        }
        w.good += 1;
        if w.good >= 4 * w.size {
            w.good = 0;
            w.backoffs = w.backoffs.saturating_sub(1);
            if w.size < self.max {
                w.size += 1;
                if w.debt > 0 {
                    w.debt -= 1;
                } else {
                    self.tokens.add_permits(1);
                }
            }
        }
    }
}
impl Permit<'_> {
    pub fn success(self) {
        self.gate.healthy();
    }
    pub fn throttle(self, after: Option<u64>) {
        self.gate.congested(after);
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut w = self.gate.window.lock().unwrap();
        let token = self.token.take().unwrap();
        if w.debt > 0 {
            w.debt -= 1;
            token.forget();
        } else {
            drop(token);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn concurrent_overload_halves_once_and_success_adds_one() {
        let g = Gate::new(4);
        let all = [
            g.acquire().await,
            g.acquire().await,
            g.acquire().await,
            g.acquire().await,
        ];
        for permit in all {
            permit.throttle(None);
        }
        assert_eq!(g.tokens.available_permits(), 2);
        assert!(
            tokio::time::timeout(Duration::from_millis(5), g.acquire())
                .await
                .is_err()
        );
        g.window.lock().unwrap().until = Instant::now();
        for _ in 0..8 {
            g.acquire().await.success();
        }
        assert_eq!(g.tokens.available_permits(), 3);
        assert!(Arc::ptr_eq(&gate("p", "", "a"), &gate("p", "", "a")));
        assert!(!Arc::ptr_eq(&gate("p", "", "a"), &gate("p", "", "b")));
    }
}
