# Prompt Skill Suggestions (English)

This document contains additional copy/paste prompt ideas that users can run in Claude Desktop with the `causality-mcp` MCP server.

These prompts assume a Docker-first workflow:

- Discover logs with `discover_docker_logs`
- Ingest logs with `ingest_logs`
- Analyze with `find_root_cause`, `trace_request`, `correlate_services`
- Visualize with `export_timeline` (`html`, `markdown`, `csv`)

If your logs are on a remote server, mirror them into a container (see `docker/test-server/Dockerfile.test2`) and ingest `/var/log/remote/*.log`.

## 1) Fast Triage (summary-first)

```text
Use the causality-mcp MCP tools.

I want a fast incident triage summary.

1) Ingest logs from:
docker_container = "log-causality-test2"
docker_path = "/var/log/remote/*.log"
format = "auto"

2) Run find_root_cause with:
error_pattern = "error|exception|panic|failed|timeout|fatal|killed|oom|5\\d\\d|503|500"
window_secs = 900
max_candidates = 10

3) Write a concise incident summary:
- What broke?
- When did it start?
- Which service first failed?
- What is the most likely root cause event?
- What are the next 3 checks to confirm?

Return the ingest JSON, root_cause JSON, and the written summary.
```

## 2) HTML Visualization (best trace)

```text
Use the causality-mcp MCP tools.

After ingestion, pick the best trace_id to visualize:
- Prefer a trace_id from find_root_cause candidates
- Otherwise pick the most frequent trace_id in the ingested events

1) Call trace_request for that trace_id (include_metadata=false)
2) Call export_timeline with format="html"

Return the chosen trace_id and the raw HTML output.
```

## 3) “Prometheus-style” Output (from logs only)

This MCP server does not query Prometheus directly. However, you can ask Claude to generate Prometheus-like summaries from ingested log events:

- error rate by service
- top failing endpoints (if present in logs)
- latency hints (if durations are logged)
- suggested PromQL queries (based on what fields exist)

```text
Use the causality-mcp MCP tools.

1) Ingest the logs (docker_container + docker_path or source glob).
2) Call correlate_services for a time window you choose.

Then produce:
- A Prometheus-style “dashboard draft” with sections:
  - Errors (rate by service)
  - Latency (p50/p95/p99 if available in logs)
  - Traffic (request counts if available)
  - Dependencies (service graph edges)
- Suggested PromQL queries that would compute the same metrics IF I have Prometheus metrics for these services.

Important:
- If a metric cannot be computed from logs, say “not derivable from logs” and suggest what to instrument.
```

## 4) Runbook Generator (actionable steps)

```text
Use the causality-mcp MCP tools.

Goal: produce an operations runbook for recurring incidents.

1) Ingest logs for the incident.
2) Run find_root_cause with an appropriate error_pattern and window_secs.
3) If a trace_id is found, run trace_request.

Now write a runbook:
- Symptoms
- Detection signals (log patterns)
- Immediate mitigations
- Root cause checklist (step-by-step)
- Long-term fixes
- Verification steps

Keep it concise and actionable.
```

## 5) Change Impact / Regression Check (before vs after)

Use this when you have two sets of logs (or two containers) representing “before” and “after”.

```text
Use the causality-mcp MCP tools.

I have two environments:
- BEFORE: docker_container="container-before"
- AFTER: docker_container="container-after"

1) Discover and ingest the main application logs from both containers.
2) For each environment, run find_root_cause with the same error_pattern and window_secs.
3) Compare:
- error types
- first failing service
- dependency edges (correlate_services)
- top 3 trace timelines (export_timeline markdown is fine)

Return a regression summary with clear differences and likely causes.
```

## 6) Field Mapping (service / trace_id / timestamp)

Use this when your logs do not use `service` and `trace_id` as field names.

```text
Use the causality-mcp MCP tools.

I want you to infer the correct correlation fields.

1) Run discover_docker_logs (or show samples from my log files).
2) From the samples, infer:
- which field should be used as service name
- which field should be used as trace/request ID
- which field is the timestamp (and its format)

Then call ingest_logs using:
- service_field = "<your inferred field>"
- trace_field = "<your inferred field>"
- format="auto"

After ingest, run find_root_cause and export an HTML timeline for one trace.
```

## 7) “Everything Scan” (when you don’t know paths)

```text
Use the causality-mcp MCP tools.

Container:
- docker_container = "log-causality-test2"

1) Call discover_docker_logs with:
roots=["/"]
limit=2000

2) Deduplicate by path, then classify results into:
- high signal (json/logfmt/nginx/clf, app logs)
- low signal (package manager / system noise)
- unknown

3) Ingest only the high-signal group first, then rerun root cause.

Return the final chosen list + root cause + HTML timeline.
```
