# causality-mcp-ingest

Log ingestion for `causality-mcp`.

This crate:

- Parses common log formats (JSON/NDJSON, logfmt, nginx/CLF-like).
- Auto-detects formats from samples.
- Normalizes events (timestamp, level, service, trace ID, message).
- Ingests from local file globs and from Docker containers via `docker exec`.

## Docker notes (Windows)

Docker ingestion uses an external `docker` executable.

If your process cannot find Docker (error like “program not found”), configure the binary path in the parent process environment (for the MCP server, set it in Claude Desktop config):

- `LOG_CAUSALITY_DOCKER_CMD = C:\Program Files\Docker\Docker\resources\bin\docker.exe`
