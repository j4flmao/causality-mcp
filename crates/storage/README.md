# causality-mcp-storage

Embedded persistence for `causality-mcp`.

This crate provides a small abstraction over `sled` to store ingested events and indexes so higher-level crates can query traces and time ranges efficiently.
