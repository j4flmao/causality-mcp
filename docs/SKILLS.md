# Skills & Prompting Guide (English)

This guide is a copy/paste “skills” playbook for using the `causality-mcp` MCP server to read logs, ingest them, find root cause, and export HTML timelines.

The MCP server runs tools locally on the machine that launches it (Claude Desktop). Claude only sends JSON tool calls and receives JSON responses.

## 0) Where things live (repository layout)

- `crates/`: Rust crates (ingestion, storage, causal engine, MCP server)
- `docker/test-server/`: Docker fixtures and the remote-log mirror container
  - `HOW_TO_RUN.md`: step-by-step instructions
- `docs/`: end-user guides and prompt packs
  - `CLAUDE_PROMPT_PACK.md`: short copy/paste prompts
  - `SKILLS.md`: longer playbook (this file)

## 1) What “Reading Logs” Means Here

There are two supported ways to read logs:

1. **Local files** (on the same machine as the MCP server process)
   - Use `ingest_logs` with `source` (a filesystem glob).
2. **Docker containers**
   - Use `discover_docker_logs` to find candidate log files inside a container.
   - Use `ingest_logs` with `docker_container` + `docker_path` to ingest those files.

This project intentionally documents **Docker-first workflows** and avoids “direct SSH ingestion” prompts (planned / coming soon). If your logs live on a remote server, mirror them into a container (see `docker/test-server/Dockerfile.test2`) and ingest `/var/log/remote/*.log`.

## 2) One-Time Setup (Windows + Docker)

If Docker tool calls fail with “program not found”, set an explicit Docker binary path for the MCP server via environment variable:

- `LOG_CAUSALITY_DOCKER_CMD = C:\Program Files\Docker\Docker\resources\bin\docker.exe`

In Claude Desktop, add it under the `causality-mcp` server entry in `claude_desktop_config.json`.

## 3) Tool Index (Current)

Tools exposed by the MCP server:

- `discover_docker_logs`
  - Purpose: Find likely log files inside a container and detect their format from samples.
- `ingest_logs`
  - Purpose: Ingest logs into the local index.
  - Modes:
    - Local: `source` glob
    - Docker: `docker_container` + `docker_path`
- `find_root_cause`
  - Purpose: Find likely root cause candidates for an error pattern.
- `trace_request`
  - Purpose: Reconstruct a trace timeline across services.
- `correlate_services`
  - Purpose: Build a dependency graph between services over a time range.
- `export_timeline`
  - Purpose: Export a trace timeline as `markdown`, `csv`, or `html`.

## 4) “Skill” Workflows (Copy/Paste)

### Skill A — Docker: Discover all logs (broad)

```text
Use the causality-mcp MCP tools.

Call discover_docker_logs with:
{
  "docker_container": "log-causality-test2",
  "roots": ["/"],
  "limit": 2000
}

Return the raw JSON tool result, then:
- Deduplicate by files[].path
- Print the total unique count
- Print the top 50 paths (paths only)
```

### Skill B — Docker: Mirror container → ingest everything mirrored

Use this when your container is the mirror container from `Dockerfile.test2` and mirrored logs are under `/var/log/remote`.

```text
Use the causality-mcp MCP tools.

1) Discover mirrored logs:
Call discover_docker_logs with:
{
  "docker_container": "log-causality-test2",
  "roots": ["/var/log/remote"],
  "limit": 2000
}

2) Ingest all mirrored logs:
Call ingest_logs with:
{
  "docker_container": "log-causality-test2",
  "docker_path": "/var/log/remote/*.log",
  "format": "auto"
}

Return the discovery JSON and ingest JSON.
```

### Skill C — Docker: Ingest selected files (best signal)

```text
Use the causality-mcp MCP tools.

From a discovery list, ingest the top 5–10 most useful logs:
- Prefer formats: json, logfmt, nginx, clf
- Prefer paths: /var/log/app, /app/logs, /var/log/remote, /logs
- Skip package-manager logs unless they contain errors.

For each chosen file, call ingest_logs with:
{
  "docker_container": "log-causality-test2",
  "docker_path": "<exact path>",
  "format": "auto"
}

Return all ingest results.
```

### Skill D — Root cause analysis (after ingestion)

```text
Use the causality-mcp MCP tools.

Call find_root_cause with:
{
  "error_pattern": "error|exception|panic|failed|timeout|fatal|killed|oom|5\\d\\d|503|500",
  "window_secs": 900,
  "max_candidates": 20
}

Return the raw JSON.
Then explain the top 3 candidates in plain English (what happened, where, why).
```

### Skill E — HTML timeline (trace visualization)

```text
Use the causality-mcp MCP tools.

Pick a trace_id (either from find_root_cause results or the most frequent trace_id in ingested data).

1) Call trace_request:
{
  "trace_id": "<trace_id>",
  "include_metadata": false
}

2) Call export_timeline:
{
  "trace_id": "<trace_id>",
  "format": "html"
}

Return:
- trace_request JSON
- the raw HTML output (no markdown wrappers)
```

### Skill F — Local files: ingest + root cause + HTML

```text
Use the causality-mcp MCP tools.

1) Ingest:
{
  "source": "D:/logs/myapp/**/*.log",
  "format": "auto"
}

2) Root cause:
{
  "error_pattern": "error|exception|panic|failed|timeout|5\\d\\d",
  "window_secs": 300,
  "max_candidates": 10
}

3) If a trace_id exists, export HTML timeline:
{
  "trace_id": "<trace_id>",
  "format": "html"
}
```

## 5) Practical Tips

### Choosing `roots` (Docker discovery)

Start narrow, then expand:

- Narrow: `["/var/log/remote"]` (mirror container), `["/var/log/app"]` (fixture), `["/app/logs", "/logs"]` (app conventions)
- Broad: `["/"]` (only when needed; use a higher `limit`)

### Choosing `docker_path` (ingestion)

- Specific file: `/var/log/app/json.log`
- Many files: `/var/log/app/*.log`
- Mirrored logs: `/var/log/remote/*.log`

### Avoid noisy system logs (unless debugging OS issues)

Package manager logs often have low signal for app outages:

- `/var/log/apt/*`, `/var/log/dpkg.log`, `/var/log/alternatives.log`

## 6) Troubleshooting

### “docker exec ... program not found”

The MCP process cannot find Docker in its PATH. Fix by setting:

- `LOG_CAUSALITY_DOCKER_CMD` to the full path of `docker.exe` (Windows)

Then restart Claude Desktop so the MCP process picks up the environment.

### “No candidates” from `find_root_cause`

- Ingest may not have included error lines; expand `docker_path` patterns or increase discovery `limit`.
- Widen the pattern: add `warn`, `critical`, `refused`, `unavailable`, `retry`.
- Increase `window_secs`.
