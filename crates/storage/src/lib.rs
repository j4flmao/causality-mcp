use std::path::Path;

use causality_mcp_types::{CausalEvent, CausalityError, EventId, TimestampNs};
use sled::{Db, Tree};

#[derive(Clone)]
pub struct Storage {
    db: Db,
    events: Tree,
    timeline: Tree,
    traces: Tree,
}

impl Storage {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, CausalityError> {
        let db = sled::open(path.as_ref())
            .map_err(|e| CausalityError::Storage(format!("sled open failed: {e}")))?;
        let events = db
            .open_tree("events")
            .map_err(|e| CausalityError::Storage(format!("open tree events failed: {e}")))?;
        let timeline = db
            .open_tree("timeline")
            .map_err(|e| CausalityError::Storage(format!("open tree timeline failed: {e}")))?;
        let traces = db
            .open_tree("traces")
            .map_err(|e| CausalityError::Storage(format!("open tree traces failed: {e}")))?;

        Ok(Self {
            db,
            events,
            timeline,
            traces,
        })
    }

    pub fn insert_event(&self, event: &CausalEvent) -> Result<(), CausalityError> {
        let id_key = event.id.as_bytes().to_vec();
        let value =
            bincode::serialize(event).map_err(|e| CausalityError::Storage(format!("{e}")))?;

        self.events
            .insert(&id_key, value)
            .map_err(|e| CausalityError::Storage(format!("events insert failed: {e}")))?;

        let mut timeline_key = Vec::with_capacity(8 + 16);
        timeline_key.extend_from_slice(&(event.timestamp.0 as u64).to_be_bytes());
        timeline_key.extend_from_slice(event.id.as_bytes());
        self.timeline
            .insert(timeline_key, id_key.clone())
            .map_err(|e| CausalityError::Storage(format!("timeline insert failed: {e}")))?;

        if let Some(trace_id) = &event.trace_id {
            let mut trace_key = Vec::with_capacity(trace_id.len() + 1 + 8 + 16);
            trace_key.extend_from_slice(trace_id.as_bytes());
            trace_key.push(0);
            trace_key.extend_from_slice(&(event.timestamp.0 as u64).to_be_bytes());
            trace_key.extend_from_slice(event.id.as_bytes());
            self.traces
                .insert(trace_key, id_key)
                .map_err(|e| CausalityError::Storage(format!("traces insert failed: {e}")))?;
        }

        Ok(())
    }

    pub fn flush(&self) -> Result<(), CausalityError> {
        self.db
            .flush()
            .map_err(|e| CausalityError::Storage(format!("sled flush failed: {e}")))?;
        Ok(())
    }

    pub fn get_event(&self, id: &EventId) -> Result<Option<CausalEvent>, CausalityError> {
        let value = self
            .events
            .get(id.as_bytes())
            .map_err(|e| CausalityError::Storage(format!("events get failed: {e}")))?;

        let Some(value) = value else {
            return Ok(None);
        };
        let event =
            bincode::deserialize(&value).map_err(|e| CausalityError::Storage(format!("{e}")))?;
        Ok(Some(event))
    }

    pub fn get_trace_events(&self, trace_id: &str) -> Result<Vec<CausalEvent>, CausalityError> {
        let mut prefix = Vec::with_capacity(trace_id.len() + 1);
        prefix.extend_from_slice(trace_id.as_bytes());
        prefix.push(0);

        let mut out = Vec::new();
        for item in self.traces.scan_prefix(prefix) {
            let (_, event_id_bytes) =
                item.map_err(|e| CausalityError::Storage(format!("traces scan failed: {e}")))?;
            let event_id = EventId::try_from_slice(&event_id_bytes)?;
            if let Some(event) = self.get_event(&event_id)? {
                out.push(event);
            }
        }

        out.sort_by_key(|e| (e.timestamp.0, e.id.to_hex()));
        Ok(out)
    }

    pub fn scan_time_range(
        &self,
        from: TimestampNs,
        to: TimestampNs,
    ) -> Result<Vec<CausalEvent>, CausalityError> {
        let mut start = Vec::with_capacity(8);
        start.extend_from_slice(&(from.0 as u64).to_be_bytes());
        let mut end = Vec::with_capacity(8);
        end.extend_from_slice(&(to.0 as u64).to_be_bytes());

        let mut out = Vec::new();
        for item in self.timeline.range(start..end) {
            let (_, event_id_bytes) =
                item.map_err(|e| CausalityError::Storage(format!("timeline scan failed: {e}")))?;
            let event_id = EventId::try_from_slice(&event_id_bytes)?;
            if let Some(event) = self.get_event(&event_id)? {
                out.push(event);
            }
        }
        Ok(out)
    }

    pub fn iter_all_events(&self) -> Result<Vec<CausalEvent>, CausalityError> {
        let mut out = Vec::new();
        for item in self.events.iter() {
            let (_, value) =
                item.map_err(|e| CausalityError::Storage(format!("events iter failed: {e}")))?;
            let event = bincode::deserialize(&value)
                .map_err(|e| CausalityError::Storage(format!("{e}")))?;
            out.push(event);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use causality_mcp_types::{EventId, Level};
    use std::path::PathBuf;

    fn temp_db_path() -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "causality-mcp-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        p
    }

    fn event(trace_id: Option<&str>, ts: i64, msg: &str) -> CausalEvent {
        let id = EventId::hash_bytes(&[&ts.to_be_bytes(), msg.as_bytes()]);
        CausalEvent {
            id,
            timestamp: TimestampNs(ts),
            lamport: 0,
            service: "svc".to_string(),
            trace_id: trace_id.map(|s| s.to_string()),
            level: Level::Info,
            message: msg.to_string(),
            parent_id: None,
            fields: vec![],
        }
    }

    #[test]
    fn trace_index_returns_events_in_time_order() {
        let path = temp_db_path();
        std::fs::create_dir_all(&path).unwrap();
        let storage = Storage::open(&path).unwrap();

        storage.insert_event(&event(Some("t1"), 2, "b")).unwrap();
        storage.insert_event(&event(Some("t1"), 1, "a")).unwrap();

        let got = storage.get_trace_events("t1").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].message, "a");
        assert_eq!(got[1].message, "b");
    }
}
