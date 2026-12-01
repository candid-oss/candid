use crate::http::{write_response, Conn, HttpResponse};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_SUBSCRIBERS: usize = 8;

/// Subscribers of `GET /local/events`. A subscriber that cannot take a line within a second is dropped.
/// Publishing `data` or `power` also wakes the background thread ([`crate::background`]); the thread itself
/// announces without waking.
#[derive(Default)]
pub struct Feed {
    subscribers: Mutex<Vec<Box<dyn Conn + Send>>>,
    seq: AtomicU64,
    wake: Arc<crate::background::Wake>,
}

impl Feed {
    fn line(&self, kind: &str) -> Vec<u8> {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let mut out = serde_json::to_vec(&json!({"type": kind, "seq": seq})).unwrap_or_default();
        out.push(b'\n');
        out
    }

    pub(super) fn subscribe(&self, mut stream: impl Conn + Send + 'static) {
        let mut subs = self.subscribers.lock().unwrap_or_else(|p| p.into_inner());
        if subs.len() >= MAX_SUBSCRIBERS {
            write_response(&mut stream, &HttpResponse::error(503, "busy", "订阅数已满。"));
            return;
        }
        let _ = stream.write_timeout(Some(Duration::from_secs(1)));
        let head = b"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n";
        let hello = self.line("hello");
        if stream.write_all(head).and_then(|_| stream.write_all(&hello)).and_then(|_| stream.flush()).is_ok() {
            subs.push(Box::new(stream));
        }
    }

    /// Sends `{"type": kind, "seq": n}` to every subscriber; `data` wakes the background thread and `power` makes it
    /// look at waiting jobs again.
    pub fn publish(&self, kind: &str) {
        match kind {
            "data" => self.wake.wake(),
            "power" => self.wake.invalidate(),
            _ => {}
        }
        self.announce(kind);
    }

    /// The background thread's wake signal.
    pub fn wake(&self) -> &Arc<crate::background::Wake> {
        &self.wake
    }

    /// Sends `{"type": kind, "seq": n}` without waking anything (the background thread reporting its own work).
    pub fn announce(&self, kind: &str) {
        let line = self.line(kind);
        let mut subs = self.subscribers.lock().unwrap_or_else(|p| p.into_inner());
        subs.retain_mut(|s| s.write_all(&line).and_then(|_| s.flush()).is_ok());
    }

    pub fn subscriber_count(&self) -> usize {
        self.subscribers.lock().map(|s| s.len()).unwrap_or(0)
    }

    pub fn close_all(&self) {
        for s in self.subscribers.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            s.close();
        }
    }
}
