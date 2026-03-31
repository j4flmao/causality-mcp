use std::fmt;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TimestampNs(pub i64);

impl TimestampNs {
    pub fn now() -> Self {
        Self(Utc::now().timestamp_nanos_opt().unwrap_or(0))
    }

    pub fn from_rfc3339(s: &str) -> Result<Self, CausalityError> {
        let dt = DateTime::parse_from_rfc3339(s)
            .map_err(|e| CausalityError::Config(format!("invalid RFC3339 timestamp: {e}")))?;
        Ok(Self(dt.timestamp_nanos_opt().unwrap_or(0)))
    }

    pub fn to_utc(self) -> DateTime<Utc> {
        let secs = self.0.div_euclid(1_000_000_000);
        let nanos = self.0.rem_euclid(1_000_000_000) as u32;
        Utc.timestamp_opt(secs, nanos)
            .single()
            .unwrap_or_else(Utc::now)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Unknown,
}

impl Level {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "trace" => Self::Trace,
            "debug" => Self::Debug,
            "info" => Self::Info,
            "warn" | "warning" => Self::Warn,
            "error" | "err" => Self::Error,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId([u8; 16]);

impl EventId {
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn try_from_slice(slice: &[u8]) -> Result<Self, CausalityError> {
        if slice.len() != 16 {
            return Err(CausalityError::Protocol(
                "invalid event id byte length".into(),
            ));
        }
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(slice);
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(32);
        for b in self.0 {
            out.push(nibble_to_hex((b >> 4) & 0xF));
            out.push(nibble_to_hex(b & 0xF));
        }
        out
    }

    pub fn from_hex(s: &str) -> Result<Self, CausalityError> {
        let s = s.trim();
        if s.len() != 32 {
            return Err(CausalityError::Protocol(
                "invalid event id hex length".into(),
            ));
        }
        let mut bytes = [0u8; 16];
        for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
            let hi = hex_to_nibble(chunk[0])?;
            let lo = hex_to_nibble(chunk[1])?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }

    pub fn hash_bytes(parts: &[&[u8]]) -> Self {
        Self(fnv1a_128(parts))
    }
}

impl fmt::Debug for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("EventId").field(&self.to_hex()).finish()
    }
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_hex())
    }
}

impl Serialize for EventId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for EventId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        EventId::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

fn nibble_to_hex(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => '0',
    }
}

fn hex_to_nibble(b: u8) -> Result<u8, CausalityError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(CausalityError::Protocol("invalid hex digit".into())),
    }
}

fn fnv1a_128(parts: &[&[u8]]) -> [u8; 16] {
    const OFFSET_BASIS: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013b;

    let mut hash = OFFSET_BASIS;
    for part in parts {
        for b in *part {
            hash ^= *b as u128;
            hash = hash.wrapping_mul(PRIME);
        }
    }
    hash.to_be_bytes()
}

#[derive(Debug, thiserror::Error)]
pub enum CausalityError {
    #[error("parse error in {path} at line {line}: {reason}")]
    Parse {
        path: PathBuf,
        line: u64,
        reason: String,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("trace {trace_id} not found")]
    TraceNotFound { trace_id: String },

    #[error("causal cycle detected")]
    CyclicCausality,

    #[error("MCP protocol error: {0}")]
    Protocol(String),

    #[error("configuration error: {0}")]
    Config(String),
}

#[derive(Clone, Debug)]
pub struct ParsedEvent<'src> {
    pub timestamp: TimestampNs,
    pub service: &'src str,
    pub trace_id: Option<&'src str>,
    pub level: Level,
    pub message: &'src str,
    pub fields: SmallVec<[(&'src str, &'src str); 8]>,
    pub parent_id: Option<&'src str>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CausalEvent {
    pub id: EventId,
    pub timestamp: TimestampNs,
    pub lamport: u64,
    pub service: String,
    pub trace_id: Option<String>,
    pub level: Level,
    pub message: String,
    pub parent_id: Option<EventId>,
    pub fields: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IngestResult {
    pub events: u64,
    pub services: Vec<String>,
    pub time_range: Option<(TimestampNs, TimestampNs)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RootCauseCandidate {
    pub confidence: f64,
    pub root: CausalEvent,
    pub failure: CausalEvent,
    pub path: Vec<CausalEvent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RootCauseResult {
    pub candidates: Vec<RootCauseCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceEdgeStats {
    pub from: String,
    pub to: String,
    pub calls: u64,
    pub mean_latency_ms: f64,
    pub p99_latency_ms: f64,
    pub error_rate: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceGraphResult {
    pub edges: Vec<ServiceEdgeStats>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceResult {
    pub trace_id: String,
    pub events: Vec<CausalEvent>,
}
