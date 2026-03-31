use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Command;
use std::process::Output;

use causality_mcp_storage::Storage;
use causality_mcp_types::{CausalEvent, CausalityError, EventId, IngestResult, Level, TimestampNs};
use chrono::DateTime;
use glob::glob;
use regex::Regex;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct IngestConfig {
    pub max_line_bytes: usize,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self {
            max_line_bytes: 65_536,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CorrelationConfig {
    pub trace_id_fields: Vec<String>,
    pub service_fields: Vec<String>,
}

impl Default for CorrelationConfig {
    fn default() -> Self {
        Self {
            trace_id_fields: vec!["trace_id".into()],
            service_fields: vec!["service".into()],
        }
    }
}

#[derive(Clone, Debug)]
pub struct CustomFormatConfig {
    pub pattern: String,
    pub timestamp_format: String,
    pub detect_prefix: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FormatsConfig {
    pub custom: Option<CustomFormatConfig>,
}

#[derive(Clone, Debug)]
pub struct DockerIngestRequest {
    pub docker_command: String,
    pub container: String,
    pub path: String,
}

#[derive(Clone, Debug)]
struct DockerRunner {
    binary_path: String,
}

impl DockerRunner {
    fn new(binary_path: &str) -> Self {
        Self {
            binary_path: binary_path.to_string(),
        }
    }

    fn exec_sh(&self, container: &str, script: &str) -> Result<Output, CausalityError> {
        Command::new(&self.binary_path)
            .args(["exec", "-i", container, "sh", "-lc", script])
            .output()
            .map_err(|e| {
                let hint = if e.kind() == std::io::ErrorKind::NotFound {
                    " (hint: set LOG_CAUSALITY_DOCKER_CMD to the full path of docker.exe, or add docker to PATH)"
                } else {
                    ""
                };
                CausalityError::Protocol(format!(
                    "failed to run docker exec (docker_command={}): {e}{}",
                    self.binary_path, hint
                ))
            })
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DiscoveredFile {
    pub path: String,
    pub format: String,
    pub sample: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct DiscoveryResult {
    pub container: String,
    pub roots: Vec<String>,
    pub files: Vec<DiscoveredFile>,
}

struct StreamIngestParams<'a> {
    storage: &'a Storage,
    format: &'a str,
    since: Option<TimestampNs>,
    cfg: &'a IngestConfig,
    corr: &'a CorrelationConfig,
    formats: &'a FormatsConfig,
}

pub fn ingest_sources(
    storage: &Storage,
    source: &str,
    format: &str,
    since: Option<TimestampNs>,
    cfg: &IngestConfig,
    corr: &CorrelationConfig,
    formats: &FormatsConfig,
) -> Result<IngestResult, CausalityError> {
    let mut files = Vec::new();
    if source == "stdin" {
        return Err(CausalityError::Protocol(
            "source=stdin is not supported via MCP stdio transport".into(),
        ));
    }
    for entry in glob(source).map_err(|e| CausalityError::Protocol(format!("invalid glob: {e}")))? {
        let path = entry.map_err(|e| {
            CausalityError::Io(std::io::Error::new(e.error().kind(), e.to_string()))
        })?;
        if path.is_file() {
            files.push(path);
        }
    }

    if files.is_empty() {
        return Ok(IngestResult {
            events: 0,
            services: vec![],
            time_range: None,
        });
    }

    let mut services = HashSet::<String>::new();
    let mut total = 0u64;
    let mut min_ts: Option<TimestampNs> = None;
    let mut max_ts: Option<TimestampNs> = None;

    let custom_re = formats
        .custom
        .as_ref()
        .map(|c| Regex::new(&c.pattern))
        .transpose()
        .map_err(|e| CausalityError::Config(format!("invalid custom regex: {e}")))?;

    for path in files {
        let detected = if format == "auto" {
            detect_format(&path, formats)?
        } else {
            format.to_string()
        };

        let file = File::open(&path)?;
        let reader = BufReader::new(file);
        for (idx, line) in reader.lines().enumerate() {
            let mut line = line?;
            if line.len() > cfg.max_line_bytes {
                line.truncate(cfg.max_line_bytes);
            }

            let parsed = parse_line(&detected, &line, &path, corr, formats, custom_re.as_ref())
                .map_err(|reason| CausalityError::Parse {
                    path: path.clone(),
                    line: (idx + 1) as u64,
                    reason,
                })?;

            if let Some(event) = parsed {
                if let Some(since) = since {
                    if event.timestamp.0 < since.0 {
                        continue;
                    }
                }
                services.insert(event.service.to_string());
                total += 1;
                min_ts = Some(
                    min_ts.map_or(event.timestamp, |m| TimestampNs(m.0.min(event.timestamp.0))),
                );
                max_ts = Some(
                    max_ts.map_or(event.timestamp, |m| TimestampNs(m.0.max(event.timestamp.0))),
                );
                storage.insert_event(&event)?;
            }
        }
    }

    Ok(IngestResult {
        events: total,
        services: services.into_iter().collect(),
        time_range: min_ts.zip(max_ts),
    })
}

pub fn ingest_docker(
    storage: &Storage,
    req: &DockerIngestRequest,
    format: &str,
    since: Option<TimestampNs>,
    cfg: &IngestConfig,
    corr: &CorrelationConfig,
    formats: &FormatsConfig,
) -> Result<IngestResult, CausalityError> {
    let docker = DockerRunner::new(&req.docker_command);
    let remote = format!("docker://{}/{}", req.container, req.path);
    let script = build_cat_script(&req.path)?;
    let output = docker.exec_sh(&req.container, &script)?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(CausalityError::Protocol(format!(
            "docker exec failed: {}",
            if stderr.is_empty() {
                "unknown error"
            } else {
                &stderr
            }
        )));
    }

    let params = StreamIngestParams {
        storage,
        format,
        since,
        cfg,
        corr,
        formats,
    };
    ingest_text_stream(&params, &remote, &String::from_utf8_lossy(&output.stdout))
}

fn detect_format(path: &Path, formats: &FormatsConfig) -> Result<String, CausalityError> {
    let mut sample = Vec::new();
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    reader.take(4096).read_to_end(&mut sample)?;

    Ok(detect_format_from_sample(&sample, formats))
}

fn detect_format_from_sample(sample: &[u8], formats: &FormatsConfig) -> String {
    if sample.iter().copied().find(|b| !b" \t\r\n".contains(b)) == Some(b'{') {
        return "json".into();
    }

    let s = String::from_utf8_lossy(sample);
    if looks_like_logfmt(&s) {
        return "logfmt".into();
    }

    if looks_like_nginx_or_clf(&s) {
        if s.contains('"') && s.matches('"').count() >= 2 {
            return "nginx".into();
        }
        return "clf".into();
    }

    if let Some(custom) = &formats.custom {
        if let Some(prefix) = &custom.detect_prefix {
            if !prefix.is_empty() && s.contains(prefix) {
                return "custom".into();
            }
        }
    }

    "unknown".into()
}

fn ingest_text_stream(
    params: &StreamIngestParams<'_>,
    virtual_path: &str,
    text: &str,
) -> Result<IngestResult, CausalityError> {
    let mut services = HashSet::<String>::new();
    let mut total = 0u64;
    let mut min_ts: Option<TimestampNs> = None;
    let mut max_ts: Option<TimestampNs> = None;

    let custom_re = params
        .formats
        .custom
        .as_ref()
        .map(|c| Regex::new(&c.pattern))
        .transpose()
        .map_err(|e| CausalityError::Config(format!("invalid custom regex: {e}")))?;

    let detected = if params.format == "auto" {
        detect_format_from_sample(text.as_bytes(), params.formats)
    } else {
        params.format.to_string()
    };

    let path = std::path::PathBuf::from(virtual_path);
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut line = line.to_string();
        if line.len() > params.cfg.max_line_bytes {
            line.truncate(params.cfg.max_line_bytes);
        }
        let parsed = parse_line(
            &detected,
            &line,
            &path,
            params.corr,
            params.formats,
            custom_re.as_ref(),
        )
        .map_err(|reason| CausalityError::Parse {
            path: path.clone(),
            line: (idx + 1) as u64,
            reason,
        })?;
        if let Some(event) = parsed {
            if let Some(since) = params.since {
                if event.timestamp.0 < since.0 {
                    continue;
                }
            }
            services.insert(event.service.to_string());
            total += 1;
            min_ts =
                Some(min_ts.map_or(event.timestamp, |m| TimestampNs(m.0.min(event.timestamp.0))));
            max_ts =
                Some(max_ts.map_or(event.timestamp, |m| TimestampNs(m.0.max(event.timestamp.0))));
            params.storage.insert_event(&event)?;
        }
    }

    Ok(IngestResult {
        events: total,
        services: services.into_iter().collect(),
        time_range: min_ts.zip(max_ts),
    })
}

fn shell_escape_single_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn build_cat_script(path: &str) -> Result<String, CausalityError> {
    if path.contains('*') || path.contains('?') || path.contains('[') {
        if !is_safe_shell_glob(path) {
            return Err(CausalityError::Protocol(
                "unsafe characters in remote path glob".into(),
            ));
        }
        Ok(format!("cat -- {path}"))
    } else {
        Ok(format!("cat -- {}", shell_escape_single_arg(path)))
    }
}

fn is_safe_shell_glob(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '.' | '_' | '-' | '*' | '?' | '[' | ']' | '{' | '}')
    })
}

fn looks_like_logfmt(s: &str) -> bool {
    let first = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    first.contains('=') && !first.trim_start().starts_with('{')
}

pub fn discover_docker_logs(
    docker_command: &str,
    container: &str,
    roots: Option<&[String]>,
    limit: usize,
) -> Result<DiscoveryResult, CausalityError> {
    let docker = DockerRunner::new(docker_command);
    let default_roots = vec![
        "/var/log".to_string(),
        "/logs".to_string(),
        "/app/logs".to_string(),
        "/usr/local/var/log".to_string(),
        "/opt/logs".to_string(),
        "/srv/logs".to_string(),
    ];
    let roots = roots.map(|r| r.to_vec()).unwrap_or(default_roots);
    let joined = roots
        .iter()
        .map(|r| shell_escape_single_arg(r))
        .collect::<Vec<_>>()
        .join(" ");

    let list_script = format!(
        "set -e; for d in {}; do [ -d \"$d\" ] && find \"$d\" -type f \\( -name '*.log' -o -name '*.json' -o -name '*.ndjson' \\) 2>/dev/null; done | head -n {}",
        joined, limit
    );
    let out = docker
        .exec_sh(container, &list_script)
        .map_err(|e| CausalityError::Protocol(format!("docker exec list failed: {e}")))?;
    if !out.status.success() {
        return Err(CausalityError::Protocol(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    let paths: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(limit)
        .map(|s| s.to_string())
        .collect();

    let mut files = Vec::new();
    for p in paths {
        let sample_script = format!("head -c 4096 -- {}", shell_escape_single_arg(&p));
        let out = docker
            .exec_sh(container, &sample_script)
            .map_err(|e| CausalityError::Protocol(format!("docker exec head failed: {e}")))?;
        if !out.status.success() {
            continue;
        }
        let sample = String::from_utf8_lossy(&out.stdout).to_string();
        let fmt = detect_format_from_sample(sample.as_bytes(), &FormatsConfig::default());
        files.push(DiscoveredFile {
            path: p,
            format: fmt,
            sample,
        });
    }

    Ok(DiscoveryResult {
        container: container.to_string(),
        roots,
        files,
    })
}

fn looks_like_nginx_or_clf(s: &str) -> bool {
    let first = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    first.contains('[') && first.contains(']') && first.contains('"')
}

fn parse_line(
    format: &str,
    line: &str,
    path: &Path,
    corr: &CorrelationConfig,
    formats: &FormatsConfig,
    custom_re: Option<&Regex>,
) -> Result<Option<CausalEvent>, String> {
    match format {
        "json" => parse_json(line, corr).map(Some),
        "logfmt" => parse_logfmt(line, corr).map(Some),
        "nginx" => parse_nginx(line, path).map(Some),
        "clf" => parse_clf(line, path).map(Some),
        "custom" => parse_custom(line, corr, formats, custom_re).map(Some),
        "unknown" => parse_unknown(line, path).map(Some),
        other => Err(format!("unsupported format: {other}")),
    }
    .or_else(|e| Ok(Some(parse_unparsed(line, path, e))))
}

fn parse_json(line: &str, corr: &CorrelationConfig) -> Result<CausalEvent, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let obj = v
        .as_object()
        .ok_or_else(|| "json line is not an object".to_string())?;

    let ts = extract_timestamp(obj).ok_or_else(|| "missing timestamp".to_string())?;
    let level = extract_str(obj, &["level", "severity", "lvl", "log_level"])
        .map(Level::from_str_lossy)
        .unwrap_or(Level::Unknown);

    let service = extract_by_aliases(obj, &corr.service_fields)
        .or_else(|| extract_str(obj, &["service", "app", "source", "component", "logger"]))
        .unwrap_or("unknown");

    let trace_id = extract_by_aliases(obj, &corr.trace_id_fields).or_else(|| {
        extract_str(
            obj,
            &[
                "trace_id",
                "request_id",
                "req_id",
                "x-request-id",
                "traceId",
            ],
        )
    });

    let message = extract_str(obj, &["message", "msg", "text", "body"]).unwrap_or("");
    let parent_id = extract_str(obj, &["parent_id", "parentId"]);

    let mut fields: Vec<(String, String)> = Vec::new();
    for (k, v) in obj.iter() {
        if matches!(
            k.as_str(),
            "timestamp"
                | "ts"
                | "time"
                | "@timestamp"
                | "datetime"
                | "level"
                | "severity"
                | "lvl"
                | "log_level"
                | "service"
                | "app"
                | "source"
                | "component"
                | "logger"
                | "trace_id"
                | "request_id"
                | "req_id"
                | "x-request-id"
                | "traceId"
                | "message"
                | "msg"
                | "text"
                | "body"
                | "parent_id"
                | "parentId"
        ) {
            continue;
        }
        if let Some(s) = v.as_str() {
            fields.push((k.to_string(), s.to_string()));
        } else if v.is_number() || v.is_boolean() {
            fields.push((k.to_string(), v.to_string()));
        }
    }

    Ok(build_event(
        ts, service, trace_id, level, message, parent_id, fields,
    ))
}

fn parse_logfmt(line: &str, corr: &CorrelationConfig) -> Result<CausalEvent, String> {
    let kv = parse_logfmt_pairs(line)?;

    let ts = kv
        .get("timestamp")
        .or_else(|| kv.get("ts"))
        .or_else(|| kv.get("time"))
        .ok_or_else(|| "missing timestamp".to_string())
        .and_then(|s| parse_timestamp_value_str(s))?;

    let level = kv
        .get("level")
        .or_else(|| kv.get("severity"))
        .map(|s| Level::from_str_lossy(s))
        .unwrap_or(Level::Unknown);

    let service = corr
        .service_fields
        .iter()
        .find_map(|k| kv.get(k.as_str()).copied())
        .or_else(|| kv.get("service").copied())
        .or_else(|| kv.get("app").copied())
        .unwrap_or("unknown");

    let trace_id = corr
        .trace_id_fields
        .iter()
        .find_map(|k| kv.get(k.as_str()).copied())
        .or_else(|| kv.get("trace_id").copied())
        .or_else(|| kv.get("request_id").copied())
        .or_else(|| kv.get("req_id").copied());

    let message = kv
        .get("message")
        .or_else(|| kv.get("msg"))
        .copied()
        .unwrap_or("");

    let parent_id = kv.get("parent_id").copied();

    let mut fields: Vec<(String, String)> = Vec::new();
    for (k, v) in kv.iter() {
        if k == "timestamp"
            || k == "ts"
            || k == "time"
            || k == "level"
            || k == "severity"
            || k == "service"
            || k == "app"
            || k == "trace_id"
            || k == "request_id"
            || k == "req_id"
            || k == "message"
            || k == "msg"
            || k == "parent_id"
        {
            continue;
        }
        fields.push((k.to_string(), (*v).to_string()));
    }

    Ok(build_event(
        ts, service, trace_id, level, message, parent_id, fields,
    ))
}

fn parse_nginx(line: &str, path: &Path) -> Result<CausalEvent, String> {
    let re = Regex::new(r#"^(?P<ip>\S+)\s+\S+\s+\S+\s+\[(?P<ts>[^\]]+)\]\s+"(?P<req>[^"]+)"\s+(?P<status>\d{3})\s+(?P<bytes>\S+)(?:\s+"[^"]*"\s+"[^"]*")?(?:\s+"(?P<trace>[^"]*)")?\s*$"#)
        .map_err(|e| e.to_string())?;

    let caps = re
        .captures(line)
        .ok_or_else(|| "nginx line did not match".to_string())?;
    let ts_raw = caps
        .name("ts")
        .ok_or_else(|| "missing ts".to_string())?
        .as_str();
    let dt = DateTime::parse_from_str(ts_raw, "%d/%b/%Y:%H:%M:%S %z").map_err(|e| e.to_string())?;
    let ts = TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0));

    let status: i64 = caps
        .name("status")
        .ok_or_else(|| "missing status".to_string())?
        .as_str()
        .parse::<i64>()
        .map_err(|e| e.to_string())?;

    let level = match status {
        200..=399 => Level::Info,
        400..=499 => Level::Warn,
        500..=599 => Level::Error,
        _ => Level::Unknown,
    };

    let service = derive_service_from_filename(path);
    let trace_id = caps
        .name("trace")
        .map(|m| m.as_str())
        .filter(|s| *s != "-" && !s.is_empty());

    let message = format!(
        "{} {}",
        caps.name("req").map(|m| m.as_str()).unwrap_or(""),
        caps.name("status").map(|m| m.as_str()).unwrap_or("")
    );

    let fields: Vec<(String, String)> = vec![
        (
            "ip".to_string(),
            caps.name("ip").unwrap().as_str().to_string(),
        ),
        (
            "bytes".to_string(),
            caps.name("bytes").unwrap().as_str().to_string(),
        ),
    ];

    Ok(build_event(
        ts, &service, trace_id, level, &message, None, fields,
    ))
}

fn parse_clf(line: &str, path: &Path) -> Result<CausalEvent, String> {
    let re = Regex::new(r#"^(?P<ip>\S+)\s+\S+\s+\S+\s+\[(?P<ts>[^\]]+)\]\s+"(?P<req>[^"]+)"\s+(?P<status>\d{3})\s+(?P<bytes>\S+)\s*$"#)
        .map_err(|e| e.to_string())?;
    let caps = re
        .captures(line)
        .ok_or_else(|| "clf line did not match".to_string())?;
    let ts_raw = caps
        .name("ts")
        .ok_or_else(|| "missing ts".to_string())?
        .as_str();
    let dt = DateTime::parse_from_str(ts_raw, "%d/%b/%Y:%H:%M:%S %z").map_err(|e| e.to_string())?;
    let ts = TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0));

    let status: i64 = caps
        .name("status")
        .ok_or_else(|| "missing status".to_string())?
        .as_str()
        .parse::<i64>()
        .map_err(|e| e.to_string())?;

    let level = match status {
        200..=399 => Level::Info,
        400..=499 => Level::Warn,
        500..=599 => Level::Error,
        _ => Level::Unknown,
    };

    let service = derive_service_from_filename(path);
    let message = format!(
        "{} {}",
        caps.name("req").map(|m| m.as_str()).unwrap_or(""),
        caps.name("status").map(|m| m.as_str()).unwrap_or("")
    );

    let fields: Vec<(String, String)> = vec![
        (
            "ip".to_string(),
            caps.name("ip").unwrap().as_str().to_string(),
        ),
        (
            "bytes".to_string(),
            caps.name("bytes").unwrap().as_str().to_string(),
        ),
    ];

    Ok(build_event(
        ts, &service, None, level, &message, None, fields,
    ))
}

fn parse_custom(
    line: &str,
    corr: &CorrelationConfig,
    formats: &FormatsConfig,
    custom_re: Option<&Regex>,
) -> Result<CausalEvent, String> {
    let Some(custom) = &formats.custom else {
        return Err("custom format not configured".into());
    };
    let Some(re) = custom_re else {
        return Err("custom regex not compiled".into());
    };
    let caps = re
        .captures(line)
        .ok_or_else(|| "custom line did not match".to_string())?;

    let ts_raw = caps.name("timestamp").map(|m| m.as_str()).unwrap_or("");
    let ts = if ts_raw.is_empty() {
        TimestampNs::now()
    } else {
        let dt = DateTime::parse_from_str(ts_raw, &custom.timestamp_format)
            .or_else(|_| DateTime::parse_from_rfc3339(ts_raw))
            .map_err(|e| e.to_string())?;
        TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0))
    };

    let level = caps
        .name("level")
        .map(|m| Level::from_str_lossy(m.as_str()))
        .unwrap_or(Level::Unknown);

    let service = caps
        .name("service")
        .map(|m| m.as_str())
        .unwrap_or("unknown");

    let trace_id = caps
        .name("trace_id")
        .map(|m| m.as_str())
        .or_else(|| corr.trace_id_fields.iter().find_map(|_| None::<&str>));

    let message = caps.name("message").map(|m| m.as_str()).unwrap_or("");

    let mut fields: Vec<(String, String)> = Vec::new();
    for name in re.capture_names().flatten() {
        if matches!(
            name,
            "timestamp" | "level" | "service" | "trace_id" | "message"
        ) {
            continue;
        }
        if let Some(v) = caps.name(name) {
            fields.push((name.to_string(), v.as_str().to_string()));
        }
    }

    Ok(build_event(
        ts, service, trace_id, level, message, None, fields,
    ))
}

fn parse_unknown(line: &str, path: &Path) -> Result<CausalEvent, String> {
    Ok(build_event(
        TimestampNs::now(),
        &derive_service_from_filename(path),
        None,
        Level::Unknown,
        line,
        None,
        vec![],
    ))
}

fn parse_unparsed(line: &str, path: &Path, reason: String) -> CausalEvent {
    build_event(
        TimestampNs::now(),
        &derive_service_from_filename(path),
        None,
        Level::Unknown,
        line,
        None,
        vec![("parse_error".to_string(), reason)],
    )
}

fn build_event(
    timestamp: TimestampNs,
    service: &str,
    trace_id: Option<&str>,
    level: Level,
    message: &str,
    parent_id_hex: Option<&str>,
    fields: Vec<(String, String)>,
) -> CausalEvent {
    let id = EventId::hash_bytes(&[
        &timestamp.0.to_be_bytes(),
        service.as_bytes(),
        trace_id.unwrap_or("").as_bytes(),
        message.as_bytes(),
    ]);

    let parent_id = parent_id_hex.and_then(|s| causality_mcp_types::EventId::from_hex(s).ok());

    CausalEvent {
        id,
        timestamp,
        lamport: 0,
        service: service.to_string(),
        trace_id: trace_id.map(|s| s.to_string()),
        level,
        message: message.to_string(),
        parent_id,
        fields,
    }
}

fn extract_timestamp(obj: &serde_json::Map<String, Value>) -> Option<TimestampNs> {
    let v = obj
        .get("timestamp")
        .or_else(|| obj.get("ts"))
        .or_else(|| obj.get("time"))
        .or_else(|| obj.get("@timestamp"))
        .or_else(|| obj.get("datetime"))?;

    match v {
        Value::String(s) => parse_timestamp_value_str(s).ok(),
        Value::Number(n) => {
            let i = n.as_i64()?;
            Some(parse_unix_timestamp(i))
        }
        _ => None,
    }
}

fn parse_unix_timestamp(i: i64) -> TimestampNs {
    if i > 10_i64.pow(16) {
        TimestampNs(i)
    } else if i > 10_i64.pow(10) {
        TimestampNs(i * 1_000_000)
    } else {
        TimestampNs(i * 1_000_000_000)
    }
}

fn parse_timestamp_value_str(s: &str) -> Result<TimestampNs, String> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0)));
    }
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%:z") {
        return Ok(TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0)));
    }
    if let Ok(dt) = DateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S %z") {
        return Ok(TimestampNs(dt.timestamp_nanos_opt().unwrap_or(0)));
    }
    Err("unrecognized timestamp string".into())
}

fn extract_str<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(Value::String(s)) = obj.get(*k) {
            return Some(s.as_str());
        }
    }
    None
}

fn extract_by_aliases<'a>(
    obj: &'a serde_json::Map<String, Value>,
    aliases: &[String],
) -> Option<&'a str> {
    for k in aliases {
        if let Some(Value::String(s)) = obj.get(k) {
            return Some(s.as_str());
        }
    }
    None
}

fn parse_logfmt_pairs(line: &str) -> Result<std::collections::HashMap<String, &str>, String> {
    let mut out = std::collections::HashMap::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        let key = &line[key_start..i];
        i += 1;

        let value = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let v = &line[val_start..usize::min(i, bytes.len())];
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            v
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &line[val_start..i]
        };

        out.insert(key.to_string(), value);
    }

    Ok(out)
}

fn derive_service_from_filename(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown");
    name.split('.').next().unwrap_or("unknown").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logfmt_parses_quotes_and_unquoted_values() {
        let kv =
            parse_logfmt_pairs(r#"ts=2024-01-01T14:32:00Z level=error msg="hello world" n=42"#)
                .unwrap();
        assert_eq!(kv.get("level").copied(), Some("error"));
        assert_eq!(kv.get("msg").copied(), Some("hello world"));
        assert_eq!(kv.get("n").copied(), Some("42"));
    }

    #[test]
    fn json_extracts_timestamp_and_message() {
        let corr = CorrelationConfig {
            trace_id_fields: vec!["trace_id".into()],
            service_fields: vec!["service".into()],
        };
        let e = parse_json(
            r#"{"timestamp":"2024-01-01T14:32:00Z","level":"error","service":"api","trace_id":"abc","message":"boom"}"#,
            &corr,
        )
        .unwrap();
        assert_eq!(e.service, "api");
        assert_eq!(e.trace_id.as_deref(), Some("abc"));
        assert_eq!(e.message, "boom");
        assert_eq!(e.level, Level::Error);
    }
}
