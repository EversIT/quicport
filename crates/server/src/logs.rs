use crate::backend_client::LogEntry;
use std::collections::HashMap;
use std::sync::Mutex;

const MAX_PENDING_ENTRIES_PER_TUNNEL: usize = 500;

#[derive(Default)]
pub struct LogsStore {
    pending: Mutex<HashMap<String, Vec<LogEntry>>>,
}

impl LogsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&self, tunnel_id: &str, entry: LogEntry) {
        let mut pending = self.pending.lock().unwrap();
        let queue = pending.entry(tunnel_id.to_string()).or_default();
        queue.push(entry);
        if queue.len() > MAX_PENDING_ENTRIES_PER_TUNNEL {
            let overflow = queue.len() - MAX_PENDING_ENTRIES_PER_TUNNEL;
            queue.drain(0..overflow);
        }
    }

    pub fn drain_all(&self) -> Vec<(String, Vec<LogEntry>)> {
        let mut pending = self.pending.lock().unwrap();
        pending
            .drain()
            .filter(|(_, entries)| !entries.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend_client::LogEntryType;

    fn entry(status: u16) -> LogEntry {
        LogEntry {
            time: "2026-01-01T00:00:00Z".to_string(),
            entry_type: LogEntryType::Http,
            method: Some("GET".to_string()),
            path: Some("/".to_string()),
            status: Some(status),
            remote_port: None,
            duration_ms: Some(5),
        }
    }

    #[test]
    fn append_then_drain_returns_entries_and_clears_them() {
        let store = LogsStore::new();
        store.append("tun_1", entry(200));
        store.append("tun_1", entry(404));
        let drained = store.drain_all();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].0, "tun_1");
        assert_eq!(drained[0].1.len(), 2);
        assert!(store.drain_all().is_empty());
    }

    #[test]
    fn tunnels_with_no_entries_are_not_returned() {
        let store = LogsStore::new();
        assert!(store.drain_all().is_empty());
    }

    #[test]
    fn caps_pending_entries_per_tunnel() {
        let store = LogsStore::new();
        for _ in 0..(MAX_PENDING_ENTRIES_PER_TUNNEL + 10) {
            store.append("tun_1", entry(200));
        }
        let drained = store.drain_all();
        assert_eq!(drained[0].1.len(), MAX_PENDING_ENTRIES_PER_TUNNEL);
    }

    #[test]
    fn tunnels_are_tracked_independently() {
        let store = LogsStore::new();
        store.append("tun_a", entry(200));
        store.append("tun_b", entry(500));
        let mut drained = store.drain_all();
        drained.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(drained[0].0, "tun_a");
        assert_eq!(drained[1].0, "tun_b");
    }
}
