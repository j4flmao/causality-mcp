# Log Format Reference

`causality-mcp` auto-detects the format of each log source. This document describes each supported format, its detection heuristic, and how fields are mapped to the internal event model.

---

## Auto-detection order

When `format` is set to `"auto"` (the default), each format's `detect()` method is tried in this order:

1. JSON / NDJSON
2. logfmt
3. nginx access log
4. Common Log Format (CLF)
5. Custom (if `[formats.custom]` is configured)

The first format that returns `true` from `detect()` on the first 4 KB of input wins. If no format matches, the line is logged as an unparsed string with `level = unknown`.

---

## JSON / NDJSON

**Trigger:** `format = "json"` or auto-detected when the first non-whitespace character is `{`.

**Example lines:**

```json
{"timestamp":"2024-01-01T14:32:00.123Z","level":"error","service":"api","trace_id":"abc-123","message":"upstream timeout","duration_ms":5001}
{"ts":1704115920,"severity":"WARN","app":"worker","req_id":"def-456","msg":"queue depth high","depth":8420}
```

**Field mapping:**

| Internal field | JSON keys tried (first match wins) |
|----------------|-----------------------------------|
| `timestamp` | `timestamp`, `ts`, `time`, `@timestamp`, `datetime` |
| `level` | `level`, `severity`, `lvl`, `log_level` |
| `service` | `service`, `app`, `source`, `component`, `logger` |
| `trace_id` | `trace_id`, `request_id`, `req_id`, `x-request-id`, `traceId`, `X-B3-TraceId` |
| `message` | `message`, `msg`, `text`, `body` |

All other fields are stored in the `fields` array and available via `include_metadata: true` in tool calls.

**Timestamp formats accepted:** RFC 3339, Unix seconds (integer), Unix milliseconds (integer > 10^10), Unix nanoseconds (integer > 10^16).

---

## logfmt

**Trigger:** `format = "logfmt"` or auto-detected when the line matches `key=value` pairs with no leading `{`.

**Example lines:**

```
ts=2024-01-01T14:32:00Z level=error service=api trace_id=abc-123 msg="upstream timeout" duration_ms=5001
time=2024-01-01T14:32:00Z severity=WARN app=worker req_id=def-456 msg="queue depth high" depth=8420
```

**Parsing rules:**

- Values with spaces must be quoted: `msg="hello world"`
- Keys and values are case-sensitive
- Duplicate keys: last value wins
- Unknown keys are stored in `fields`

Field mapping uses the same key aliases as JSON.

---

## nginx access log

**Trigger:** `format = "nginx"` or auto-detected when the line matches the pattern `IP - - [timestamp] "METHOD path HTTP/version" status bytes`.

**Example lines:**

```
203.0.113.42 - - [01/Jan/2024:14:32:00 +0000] "GET /api/v1/users HTTP/1.1" 200 1234 "-" "Mozilla/5.0" "abc-123"
203.0.113.42 - alice [01/Jan/2024:14:32:01 +0000] "POST /api/v1/orders HTTP/1.1" 503 89 "https://example.com" "curl/7.64.1" "-"
```

**Field extraction:**

| Internal field | Extracted from |
|----------------|----------------|
| `timestamp` | `[01/Jan/2024:14:32:00 +0000]` |
| `level` | Derived from status: 2xx → `info`, 3xx → `info`, 4xx → `warn`, 5xx → `error` |
| `service` | Filename (e.g., `api.access.log` → `api`) |
| `trace_id` | Last quoted field if present; also checks `$request_id` variable if configured |
| `message` | `"GET /api/v1/users HTTP/1.1" 200` |

**Combined log format** (with referrer and user agent) is also supported.

**Custom nginx log format:** If you use a non-standard `log_format` directive, you can configure field positions in `causality.toml`:

```toml
[formats.nginx]
# Map positional fields to names
# Positions are 1-indexed after splitting on whitespace
field_positions = { trace_id = 8, user = 2 }
```

---

## Common Log Format (CLF)

**Trigger:** `format = "clf"` or auto-detected when the line matches the CLF pattern without the combined fields.

**Example lines:**

```
203.0.113.42 - alice [01/Jan/2024:14:32:00 +0000] "GET /index.html HTTP/1.0" 200 2326
203.0.113.42 - - [01/Jan/2024:14:32:01 +0000] "POST /submit HTTP/1.1" 400 0
```

Field extraction is the same as nginx. `trace_id` is not available in pure CLF unless injected via a custom module.

---

## Custom format

**Trigger:** `format = "custom"` or auto-detected if the `[formats.custom]` section is present in `causality.toml` and the custom `detect` pattern matches.

Define the format in `causality.toml`:

```toml
[formats.custom]
# Named capture group regex
# Recognized group names: timestamp, level, service, trace_id, message
# All other groups become entries in the fields array
pattern = '''(?x)
    (?P<timestamp>\d{4}-\d{2}-\d{2}\ \d{2}:\d{2}:\d{2})
    \ \[(?P<service>[^\]]+)\]
    \ (?P<level>DEBUG|INFO|WARN|ERROR)
    \ (?P<trace_id>[a-f0-9-]{36})?
    \ (?P<message>.+)
'''

# strftime format string for the timestamp group
timestamp_format = "%Y-%m-%d %H:%M:%S"

# Substring that must appear in the first 256 bytes for auto-detection
# Leave empty to never auto-detect (explicit format = "custom" only)
detect_prefix = "MY_APP_PREFIX"
```

**Example matching the above:**

```
2024-01-01 14:32:00 [api] ERROR abc-123-def-456-789 upstream timeout after 5001ms
2024-01-01 14:32:01 [worker] WARN  queue depth reached 8420 items
```

---

## Field aliases

When scanning for `trace_id` and `service`, the engine tries a list of aliases in order. You can extend or override this list in `causality.toml`:

```toml
[correlation]
trace_id_fields = [
    "trace_id", "request_id", "x-request-id", "X-B3-TraceId",
    "uber-trace-id", "traceparent", "my_custom_request_id"
]

service_fields = [
    "service", "app", "source", "component", "logger",
    "my_custom_service_field"
]
```

---

## Adding a new format

See [CONTRIBUTING.md](CONTRIBUTING.md#adding-a-log-format-parser) for the full guide. In short: create a fixture file, implement the `Format` trait in `crates/ingest/src/parsers/`, register it, write tests, and add a row to this table.

---

## Format detection confidence

If you are unsure which format was detected for a given source, run with `--log-level debug`:

```
[DEBUG] ingest: /var/log/app.log — detected format: json (confidence: auto, 4096 byte sample)
[DEBUG] ingest: /var/log/nginx.log — detected format: nginx (confidence: auto, 4096 byte sample)
[DEBUG] ingest: /var/log/legacy.log — no format matched, storing as unparsed
```

Unparsed lines are still stored and indexed by timestamp. They appear in `trace_request` output as `level = unknown` events and are excluded from root cause analysis.
