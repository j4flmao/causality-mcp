# causality-mcp-server

MCP server binary for `causality-mcp`.

This crate provides the `causality-mcp` executable, which speaks MCP over stdio (JSON-RPC) for Claude Desktop.

Tools are implemented in Rust and run locally on the machine that launches the MCP server process.

## Install

```bash
cargo install causality-mcp-server
```

## Claude Desktop configuration (Windows sample)

```json
{
  "mcpServers": {
    "causality-mcp": {
      "command": "causality-mcp",
      "args": [
        "--config",
        "D:\\\\path\\\\to\\\\causality.toml",
        "--log-level",
        "info"
      ],
      "env": {
        "LOG_CAUSALITY_DOCKER_CMD": "C:\\\\Program Files\\\\Docker\\\\Docker\\\\resources\\\\bin\\\\docker.exe"
      }
    }
  }
}
```

## Tools

- `discover_docker_logs`
- `ingest_logs` (local files via `source`, or Docker via `docker_container` + `docker_path`)
- `find_root_cause`
- `trace_request`
- `correlate_services`
- `export_timeline` (`markdown`, `csv`, `html`)
