# Claude Prompt Pack (Copy/Paste)

This file contains copy/paste prompts for Claude Desktop when using the `causality-mcp` MCP server locally.

## Setup check (recommended once)

```text
Use the causality-mcp MCP tools.

1) Call tools/list and confirm the tools include:
discover_docker_logs, ingest_logs, find_root_cause, trace_request, export_timeline.

2) If Docker tools fail with "program not found", I will set:
LOG_CAUSALITY_DOCKER_CMD = C:\Program Files\Docker\Docker\resources\bin\docker.exe
in Claude Desktop config and restart Claude Desktop.
```

## Docker: Full scan + root cause + HTML

```text
Use the causality-mcp MCP tools.

Container:
- docker_container = "log-causality-test2"

Goal: discover logs, ingest them, find root cause, export HTML.

1) Discover log files:
Call discover_docker_logs with:
{
  "docker_container": "log-causality-test2",
  "roots": ["/var/log/remote", "/var/log", "/app/logs", "/logs"],
  "limit": 2000
}

2) Ingest all mirrored logs:
Call ingest_logs with:
{
  "docker_container": "log-causality-test2",
  "docker_path": "/var/log/remote/*.log",
  "format": "auto"
}

3) Find root cause candidates:
Call find_root_cause with:
{
  "error_pattern": "error|exception|panic|failed|timeout|fatal|killed|oom|5\\d\\d|503|500",
  "window_secs": 900,
  "max_candidates": 20
}

4) If you see a trace_id in candidates, pick the top one and export HTML:
Call export_timeline with:
{
  "trace_id": "<trace_id>",
  "format": "html"
}

Return: discovery JSON, ingest JSON, root cause JSON, chosen trace_id, and raw HTML.
```

## Docker: Fixture container quickstart

Use this for the local fixture container built from `docker/test-server/Dockerfile` (logs under `/var/log/app`).

```text
Use the causality-mcp MCP tools.

1) Discover:
Call discover_docker_logs with:
{
  "docker_container": "log-test-server",
  "roots": ["/var/log/app", "/var/log", "/logs", "/app/logs"],
  "limit": 200
}

2) Ingest the fixture logs:
Call ingest_logs with:
{
  "docker_container": "log-test-server",
  "docker_path": "/var/log/app/*.log",
  "format": "auto"
}

3) Find root cause:
Call find_root_cause with:
{
  "error_pattern": "error|exception|panic|failed|timeout|5\\d\\d|503|500",
  "window_secs": 300,
  "max_candidates": 10
}

4) Export HTML for a trace_id you see (often t1/t2/t3/t4):
Call export_timeline with:
{
  "trace_id": "<trace_id>",
  "format": "html"
}
```

## Docker: “Find everything” (broad discovery)

```text
Use the causality-mcp MCP tools.

Call discover_docker_logs with:
{
  "docker_container": "log-causality-test2",
  "roots": ["/"],
  "limit": 2000
}

Return the raw JSON, then print a deduplicated list of all files[].path and the total count.
```

## Local files: ingest + root cause

```text
Use the causality-mcp MCP tools.

1) Ingest local logs:
Call ingest_logs with:
{
  "source": "D:/logs/myapp/**/*.log",
  "format": "auto"
}

2) Find root cause:
Call find_root_cause with:
{
  "error_pattern": "error|exception|panic|failed|timeout|5\\d\\d",
  "window_secs": 300,
  "max_candidates": 10
}

3) If a trace_id is found, call trace_request and export HTML:
trace_request:
{
  "trace_id": "<trace_id>",
  "include_metadata": false
}

export_timeline:
{
  "trace_id": "<trace_id>",
  "format": "html"
}
```

## Docker mirror container (remote server logs)

If you are using the mirror container from `docker/test-server/Dockerfile.test2`, the mirrored logs are inside the mirror container at:

- `/var/log/remote/index.txt` (hash → remote path)
- `/var/log/remote/*.log` (mirrored file contents)

Use the Docker prompts above with:

- `docker_container = "log-causality-test2"`

Native “direct SSH ingestion” prompts are intentionally omitted here (planned / coming soon).

## Troubleshooting prompt (copy/paste)

```text
Use the causality-mcp MCP tools.

I am troubleshooting ingestion/discovery. Do this:

1) Call tools/list and show the tool names.
2) If the problem involves Docker tools, tell me whether LOG_CAUSALITY_DOCKER_CMD is required and what path to use on Windows.
3) Retry the failing tool call once and return the raw error string only.
```
