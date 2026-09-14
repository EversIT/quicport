use std::collections::HashMap;
use std::sync::Mutex;
#[derive(Default)]
pub struct MetricsStore {
    counters: Mutex<HashMap<String, Counters>>,
    bytes: Mutex<HashMap<String, u64>>,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Counters {
    pub requests_total: u64,
    pub errors_total: u64,
    pub status_2xx: u64,
    pub status_3xx: u64,
    pub status_4xx: u64,
    pub status_5xx: u64,
}
impl MetricsStore {
    pub fn new() -> Self {
        Self::default()
    }
    /// Records one completed request and buckets it by HTTP status class
    /// (2xx/3xx/4xx/5xx) for request-count analytics, in addition to the
    /// existing running totals.
    pub fn bump_request_status(&self, tunnel_id: &str, status: u16) {
        let mut counters = self.counters.lock().unwrap();
        let entry = counters.entry(tunnel_id.to_string()).or_default();
        entry.requests_total += 1;
        let is_error = status >= 500;
        if is_error {
            entry.errors_total += 1;
        }
        match status / 100 {
            2 => entry.status_2xx += 1,
            3 => entry.status_3xx += 1,
            4 => entry.status_4xx += 1,
            _ => entry.status_5xx += 1,
        }
    }
    pub fn bump_bytes(&self, tunnel_id: &str, delta: u64) {
        *self
            .bytes
            .lock()
            .unwrap()
            .entry(tunnel_id.to_string())
            .or_insert(0) += delta;
    }
    pub fn drain(&self, tunnel_id: &str) -> (Counters, u64) {
        let counters = self
            .counters
            .lock()
            .unwrap()
            .remove(tunnel_id)
            .unwrap_or_default();
        let bytes = self.bytes.lock().unwrap().remove(tunnel_id).unwrap_or(0);
        (counters, bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bump_request_accumulates_totals_and_errors() {
        let store = MetricsStore::new();
        store.bump_request_status("tun_1", 200);
        store.bump_request_status("tun_1", 500);
        store.bump_request_status("tun_1", 200);
        let (counters, _) = store.drain("tun_1");
        assert_eq!(counters.requests_total, 3);
        assert_eq!(counters.errors_total, 1);
    }
    #[test]
    fn bump_request_status_buckets_by_status_class() {
        let store = MetricsStore::new();
        store.bump_request_status("tun_1", 204);
        store.bump_request_status("tun_1", 301);
        store.bump_request_status("tun_1", 404);
        store.bump_request_status("tun_1", 404);
        store.bump_request_status("tun_1", 503);
        let (counters, _) = store.drain("tun_1");
        assert_eq!(counters.status_2xx, 1);
        assert_eq!(counters.status_3xx, 1);
        assert_eq!(counters.status_4xx, 2);
        assert_eq!(counters.status_5xx, 1);
    }
    #[test]
    fn bump_bytes_accumulates_across_calls() {
        let store = MetricsStore::new();
        store.bump_bytes("tun_1", 100);
        store.bump_bytes("tun_1", 50);
        let (_, bytes) = store.drain("tun_1");
        assert_eq!(bytes, 150);
    }
    #[test]
    fn drain_resets_to_zero() {
        let store = MetricsStore::new();
        store.bump_request_status("tun_1", 200);
        store.bump_bytes("tun_1", 10);
        store.drain("tun_1");
        let (counters, bytes) = store.drain("tun_1");
        assert_eq!(counters.requests_total, 0);
        assert_eq!(bytes, 0);
    }
    #[test]
    fn tunnels_are_tracked_independently() {
        let store = MetricsStore::new();
        store.bump_request_status("tun_a", 200);
        store.bump_request_status("tun_b", 500);
        assert_eq!(store.drain("tun_a").0.requests_total, 1);
        assert_eq!(store.drain("tun_b").0.errors_total, 1);
    }
}
