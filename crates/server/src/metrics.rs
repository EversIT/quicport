use std::collections::HashMap;
use std::sync::Mutex;

/// Per-tunnel request/error counters and byte counts, drained (taken and
/// reset to zero) by the periodic metrics push loop - direct port of the
/// old `tunnelMetrics`/`tunnelBytes` maps and `bumpMetric`/`bumpBytes`
/// helpers. Delta accounting like this survives a process restart losing
/// at most one push interval's worth of counts, same trade-off as before.
#[derive(Default)]
pub struct MetricsStore {
    counters: Mutex<HashMap<String, Counters>>,
    bytes: Mutex<HashMap<String, u64>>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Counters {
    pub requests_total: u64,
    pub errors_total: u64,
}

impl MetricsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bump_request(&self, tunnel_id: &str, is_error: bool) {
        let mut counters = self.counters.lock().unwrap();
        let entry = counters.entry(tunnel_id.to_string()).or_default();
        entry.requests_total += 1;
        if is_error {
            entry.errors_total += 1;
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

    /// Takes and resets whatever has accumulated for `tunnel_id` since the
    /// last drain - the push loop calls this right before sending, so a
    /// request/byte counted between the drain and the push landing isn't
    /// lost, just carried into the next interval.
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
        store.bump_request("tun_1", false);
        store.bump_request("tun_1", true);
        store.bump_request("tun_1", false);
        let (counters, _) = store.drain("tun_1");
        assert_eq!(counters.requests_total, 3);
        assert_eq!(counters.errors_total, 1);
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
        store.bump_request("tun_1", false);
        store.bump_bytes("tun_1", 10);
        store.drain("tun_1");
        let (counters, bytes) = store.drain("tun_1");
        assert_eq!(counters.requests_total, 0);
        assert_eq!(bytes, 0);
    }

    #[test]
    fn tunnels_are_tracked_independently() {
        let store = MetricsStore::new();
        store.bump_request("tun_a", false);
        store.bump_request("tun_b", true);
        assert_eq!(store.drain("tun_a").0.requests_total, 1);
        assert_eq!(store.drain("tun_b").0.errors_total, 1);
    }
}
