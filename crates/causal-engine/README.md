# causality-mcp-causal-engine

Causal analysis engine for `causality-mcp`.

This crate builds a happens-before DAG from ingested events, assigns Lamport clocks, and surfaces:

- root cause candidates for error patterns
- trace timelines
- service dependency views

It can export trace timelines as `markdown`, `csv`, or `html`.
