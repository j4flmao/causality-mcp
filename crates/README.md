## Crates

This workspace is split into small crates so you can reuse the ingestion + causal analysis logic without the MCP server.

- `causality-mcp-types`
  - Purpose: Shared types used across the workspace.
  - Contents: timestamps, event IDs, event model, error type.
- `causality-mcp-storage`
  - Purpose: Embedded persistence for ingested events and indexes.
  - Backend: `sled`.
- `causality-mcp-ingest`
  - Purpose: Parse logs, auto-detect formats, normalize fields, and write events to storage.
  - Supports: local file globs and Docker container sources (via `docker exec`).
- `causality-mcp-causal-engine`
  - Purpose: Build a causal DAG (happens-before), assign Lamport clocks, and compute root-cause candidates.
  - Exports: `markdown`, `csv`, `html`.
- `causality-mcp-server`
  - Purpose: MCP server over stdio for Claude Desktop.
  - Tools: ingest, docker discovery, root cause, trace, correlation graph, timeline export.
