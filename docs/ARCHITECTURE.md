# Architecture

This document describes the internal design of `causality-mcp` — why each component exists, what crates it uses, and how data flows through the system.

---

## Guiding principles

**1. Zero-copy first.** Every byte of log data that can be referenced rather than copied is referenced. The ingest pipeline works on `&[u8]` slices until a value genuinely needs to outlive its source buffer, at which point it becomes `Arc<str>`. Heap allocations per log line are counted, not assumed to be free.

**2. CPU-bound and I/O-bound work run on separate executors.** Tokio handles async I/O (MCP stdio transport, file reads). Rayon handles parallel CPU-bound parsing. The two runtimes communicate via `tokio::sync::mpsc` channels with bounded capacity — backpressure is explicit, not hidden.

**3. No panics in library code.** All public functions that can fail return `Result<T, CausalityError>`. The `unwrap` and `expect` calls are reserved for initialization paths where failure is unrecoverable and the error message matters more than propagation.

**4. The type system enforces invariants.** Parsed events carry a `Validated` marker type. Correlated events carry a `Causally Ordered` marker. You cannot pass a raw `ParsedEvent` to the causal engine — the compiler will reject it.

---

## Workspace layout

```
crates/
├── types/           # Shared data types, error enum, marker types
├── ingest/          # Parsers, lexers, parallel ingestion coordinator
├── storage/         # sled wrapper, index abstraction, dashmap cache
├── causal-engine/   # DAG construction, Lamport clocks, root cause analysis
└── mcp-server/      # JSON-RPC transport, tool handlers, config loading
```

The dependency graph is strictly layered — upper crates depend on lower crates, never the reverse:

```
mcp-server
    │
    ├── causal-engine
    │       ├── storage
    │       └── types
    ├── ingest
    │       └── types
    └── storage
            └── types
```

`types` has no internal dependencies. Everything else depends on `types`. This keeps compile times fast and prevents circular dependencies.

---

## Crate: `types`

**Purpose:** Shared data types and the error hierarchy. No logic.

### Key types

```rust
/// A log event after parsing, not yet correlated.
pub struct ParsedEvent<'src> {
    pub timestamp:  Timestamp,
    pub service:    &'src str,
    pub trace_id:   Option<&'src str>,
    pub level:      Level,
    pub message:    &'src str,
    pub fields:     SmallVec<[(&'src str, &'src str); 8]>,
}

/// A log event after causality ordering — holds owned data.
pub struct CausalEvent {
    pub id:         EventId,       // content-addressed hash
    pub timestamp:  Timestamp,
    pub lamport:    u64,           // Lamport logical clock
    pub serv nhaice:    Arc<str>,
    pub trace_id:   Option<Arc<str>>,
    pub level:      Level,
    pub message:    Arc<str>,
    pub parent_id:  Option<EventId>,
}

/// Typed error hierarchy using thiserror.
#[derive(Debug, thiserror::Error)]
pub enum CausalityError {
    #[error("parse error in {source} at line {line}: {reason}")]
    Parse { source: PathBuf, line: u64, reason: String },

    #[error("storage error: {0}")]
    Storage(#[from] sled::Error),

    #[error("trace {trace_id} not found")]
    TraceNotFound { trace_id: String },

    #[error("causal cycle detected — the happens-before relation is not a DAG")]
    CyclicCausality,

    #[error("MCP protocol error: {0}")]
    Protocol(String),
}
```

`SmallVec<[T; 8]>` for log fields avoids a heap allocation for lines with eight or fewer fields (which is most of them).

---

## Crate: `ingest`

**Purpose:** Turn raw bytes into `ParsedEvent` streams as fast as possible.

### Parser stack

```
Raw bytes (&[u8])
    │
    ▼
logos lexer           ← tokenize: timestamp, key=value pairs, quoted strings
    │
    ▼
nom combinators       ← parse tokens into ParsedEvent<'src>
    │
    ▼
Format detector       ← tries JSON → logfmt → nginx → CLF → custom; first match wins
    │
    ▼
ParsedEvent<'src>     ← zero-copy references into the source buffer
```

The `logos` lexer runs a DFA generated at compile time from derive macros. It identifies token boundaries in O(n) with no backtracking. The `nom` layer then combines tokens into structured events using parser combinators.

### Why logos + nom instead of regex?

Regex engines allocate a `Match` object per capture group. For 10 million log lines, that is 10 million allocations before any parsing begins. `logos` produces a flat iterator of `Token` enum variants (stack-allocated, `Copy`). `nom` combinators work directly on the lexer output. The combination parses at memory-bandwidth speed.

### Parallel ingestion

```
File list
    │
    ▼
rayon::par_iter()     ← work-stealing across files, one task per file
    │  (CPU-bound)
    ▼
Per-file nom parser   ← 64 KB read buffer, zero-copy references into buffer
    │
    ▼
tokio::sync::mpsc     ← bounded channel (capacity = buffer_size config)
    │  (handoff)
    ▼
Storage writer        ← serial writes to sled (sled is not Send + Sync per writer)
```

The bounded channel between rayon and tokio is the backpressure point. If the storage writer falls behind, rayon threads block on `send`, naturally throttling ingestion without any explicit rate limiting.

### Bloom filter dedup

Each ingested event's ID is derived from `hash(timestamp + service + message)`. Before inserting, we check the bloom filter. Duplicate log lines (from log rotation, replayed archives, or double-ingestion) are dropped without hitting sled at all. The false-positive rate is configurable in `causality.toml`; the default (0.1%) means roughly 1 in 1000 unique events is incorrectly skipped.

---

## Crate: `storage`

**Purpose:** Durable index of `CausalEvent` records with fast lookup by event ID, trace ID, and time range.

### Why sled?

`sled` is pure Rust, embeds without a C build dependency, and provides a lock-free B-tree with MVCC. The alternatives:

- **SQLite via `rusqlite`**: Requires linking libsqlite3-sys (C). Adds complexity to cross-compilation and musl builds.
- **RocksDB via `rust-rocksdb`**: Also C. Heavier. More tuning surface area.
- **In-memory `BTreeMap`**: Fast, but doesn't survive process restart. Large log sets don't fit in RAM.

`sled` gives us persistence and range scans at acceptable overhead for the write patterns here (large sequential ingest batches, followed by random reads during query).

### Index structure

Three trees inside one sled database:

| Tree | Key | Value |
|------|-----|-------|
| `events` | `EventId` (16 bytes, content hash) | `CausalEvent` (bincode) |
| `timeline` | `(u64 timestamp_ns, EventId)` | `EventId` (pointer) |
| `traces` | `(Arc<str> trace_id, u64 timestamp_ns)` | `EventId` (pointer) |

Range scans on `timeline` answer time-window queries. Prefix scans on `traces` answer trace reconstruction. Point lookups on `events` fetch the full event.

### DashMap hot cache

`DashMap<Arc<str>, Vec<EventId>>` caches the event lists for traces that are actively being queried. The causal engine holds a read lock on its entry during DAG construction. Cache eviction is LRU with a configurable maximum entry count.

---

## Crate: `causal-engine`

**Purpose:** Build the happens-before DAG, order events with Lamport clocks, and answer causal queries.

### Happens-before relation

Two events A and B satisfy A → B (A happens before B) if any of the following holds:

1. **Same trace, wall clock order** — A and B share a `trace_id`, and A's timestamp < B's timestamp (modulo `max_clock_skew_ms`).
2. **Lamport clock order** — A's lamport clock < B's lamport clock and they share a `trace_id`.
3. **Explicit parent** — B's `parent_id` field is A's `EventId`.

Rule 3 is the most reliable because it comes from the application. Rules 1 and 2 are heuristics for logs that do not carry explicit parent IDs.

### DAG construction

```rust
// petgraph::Graph with EventId nodes and unit () edges
type CausalGraph = DiGraph<EventId, ()>;
```

The causal engine builds one graph per trace. Edges encode the happens-before relation. After construction, `petgraph::algo::toposort` gives the causal order. `petgraph::algo::dijkstra` from a failure node backward gives the critical path for root cause analysis.

Cycle detection is built into toposort — if a cycle is found (which indicates a clock skew bug or log corruption), we return `CausalityError::CyclicCausality` rather than silently producing incorrect output.

### Root cause algorithm

```
1. Find all events matching error_pattern within window_secs
2. For each matching event E:
   a. Run toposort on the trace graph
   b. Walk backward from E along incoming edges
   c. Find the earliest ancestor with no incoming edges (causal root)
   d. Score the candidate: score = 1.0 / (1.0 + hops_from_root)
      Fewer hops from root = higher confidence
3. Deduplicate candidates by service + message prefix
4. Return top max_candidates sorted by score descending
```

This is intentionally simple. The score is a heuristic, not a statistical model. The goal is to give Claude a ranked list of candidates with the causal path — Claude does the final reasoning.

---

## Crate: `mcp-server`

**Purpose:** MCP 1.0 JSON-RPC 2.0 transport over stdio, tool dispatch, configuration.

### Why not use an MCP SDK?

As of this writing, the Rust MCP SDK ecosystem is young. Implementing the protocol directly over serde + tokio gives us:

- No transitive dependency surprises
- Full control over error serialization
- Easier to audit (the protocol is simple — request/response JSON-RPC)

The protocol surface we implement is small: `initialize`, `tools/list`, and `tools/call`. We do not implement prompts or resources.

### Transport

```
stdin  ──▶  BufReader  ──▶  line-delimited JSON  ──▶  dispatch()
stdout ◀──  BufWriter  ◀──  JSON response         ◀──  tool handler
```

Each newline-terminated JSON object on stdin is one request. Responses are written as newline-terminated JSON to stdout. This matches the MCP stdio transport spec.

The tokio runtime runs a single `accept_loop` task. Tool handlers that do significant work (ingestion, DAG construction) spawn blocking tasks via `tokio::task::spawn_blocking` to avoid blocking the event loop.

### Tool dispatch

```rust
match request.method.as_str() {
    "tools/list"        => handle_list(state).await,
    "tools/call"        => match request.params.name.as_str() {
        "ingest_logs"       => tools::ingest_logs(state, request.params.arguments).await,
        "trace_request"     => tools::trace_request(state, request.params.arguments).await,
        "find_root_cause"   => tools::find_root_cause(state, request.params.arguments).await,
        "correlate_services"=> tools::correlate_services(state, request.params.arguments).await,
        "export_timeline"   => tools::export_timeline(state, request.params.arguments).await,
        name => Err(CausalityError::Protocol(format!("unknown tool: {name}"))),
    },
    method => Err(CausalityError::Protocol(format!("unknown method: {method}"))),
}
```

`state` is an `Arc<AppState>` shared across all handlers. It holds the storage handle, the causal engine, and the current config.

---

## Data flow: end-to-end example

Tracing a single `ingest_logs` call from Claude to response:

```
Claude Desktop
    │  stdin: {"jsonrpc":"2.0","id":1,"method":"tools/call",
    │           "params":{"name":"ingest_logs","arguments":{"source":"/var/log/app/*.log"}}}
    ▼
mcp-server: accept_loop reads line, deserializes
    │
    ▼
tools::ingest_logs() called with Arc<AppState>
    │
    ├── glob::glob() expands the pattern to file list
    │
    ├── rayon::par_iter() over file list
    │       │
    │       └── per file: open, read 64 KB chunks, run logos+nom parser
    │               │
    │               └── ParsedEvent<'src> sent over mpsc channel
    │
    ├── storage writer receives events, assigns Lamport clocks,
    │   checks bloom filter, writes to sled `events` + `timeline` + `traces` trees
    │
    └── returns IngestResult { events: 1_842_930, services: [...], time_range: [...] }
    │
    ▼
mcp-server serializes IngestResult to JSON-RPC response
    │
    ▼
stdout: {"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"..."}]}}
    │
    ▼
Claude Desktop displays result to user
```

---

## Testing strategy

### Unit tests

Each crate has a `tests/` module. Parser tests use hand-crafted log lines covering edge cases: missing fields, non-ASCII characters, nanosecond vs millisecond timestamps, extremely long messages, malformed JSON.

### Integration tests

`tests/` at workspace root contains end-to-end tests. Fixture log files in `tests/fixtures/` cover:

- Single service JSON logs
- Multi-service logfmt logs with cross-service traces
- Logs with deliberate clock skew
- Logs with duplicate events (bloom filter validation)
- Logs with a known root cause (asserted in test)

### Benchmarks

`benches/` uses `criterion`. Key benchmarks:

- `ingest_throughput` — MB/s for each supported format
- `trace_request_latency` — p50/p99 for trace reconstruction at various index sizes
- `root_cause_latency` — p50/p99 for root cause analysis

---

## Future directions

These are not planned — they are documented to show the design leaves room for them.

- **OpenTelemetry collector mode** — accept OTLP gRPC instead of (or in addition to) log files, enabling real-time correlation
- **Multi-process mode** — separate ingest and query processes connected via a Unix socket, allowing long-running ingestion without blocking the MCP server
- **Semantic similarity** — integrate a local embedding model (via `candle`) to surface related errors even when trace IDs differ
- **WASM target** — the `types`, `ingest`, and `causal-engine` crates have no OS-specific dependencies and should compile to `wasm32-wasi` for browser-based log analysis
