# Changelog

All notable changes to this project will be documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

---

## [0.1.0] — 2024-01-01

### Added

- Initial release
- MCP 1.0 server over stdio (JSON-RPC 2.0 transport)
- Five MCP tools: `ingest_logs`, `trace_request`, `find_root_cause`, `correlate_services`, `export_timeline`
- Log format support: JSON/NDJSON, logfmt, nginx access log, Common Log Format
- Custom format support via named capture group regex in `causality.toml`
- Zero-copy parser pipeline: `logos` lexer + `nom` combinators
- Parallel file ingestion via `rayon` work-stealing
- Bloom filter deduplication of event IDs (configurable false-positive rate)
- `sled` embedded storage with timeline B-tree and trace prefix index
- `dashmap` hot cache for active traces
- `petgraph` causal DAG with Lamport clock ordering
- Root cause analysis via backward DAG traversal with confidence scoring
- Service dependency graph with per-edge call count, mean latency, P99, error rate
- Timeline export: Markdown, OpenTelemetry JSON, Jaeger JSON, CSV
- `causality.toml` configuration file support
- `--log-dir`, `--config`, `--log-level` CLI flags
- Criterion benchmarks for ingest throughput and query latency
- Integration tests with fixture log files covering all supported formats

[Unreleased]: https://github.com/j4flmao/causality-mcp/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/j4flmao/causality-mcp/releases/tag/v0.1.0
