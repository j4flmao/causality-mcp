use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use causality_mcp_causal_engine::{CausalEngine, EngineConfig};
use causality_mcp_ingest::{CorrelationConfig, DockerIngestRequest, FormatsConfig, IngestConfig};
use causality_mcp_storage::Storage;
use causality_mcp_types::{CausalityError, TimestampNs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

struct Args {
    config: PathBuf,
    storage_path: Option<PathBuf>,
    log_level: String,
}

impl Args {
    fn parse() -> anyhow::Result<Self> {
        let mut config = PathBuf::from("causality.toml");
        let mut storage_path: Option<PathBuf> = None;
        let mut log_level = "info".to_string();

        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--config" => {
                    let v = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--config requires a value"))?;
                    config = PathBuf::from(v);
                }
                "--storage-path" => {
                    let v = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--storage-path requires a value"))?;
                    storage_path = Some(PathBuf::from(v));
                }
                "--log-level" => {
                    let v = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--log-level requires a value"))?;
                    log_level = v;
                }
                "--help" | "-h" => {
                    print_help();
                    std::process::exit(0);
                }
                "--version" | "-V" => {
                    println!("{}", env!("CARGO_PKG_VERSION"));
                    std::process::exit(0);
                }
                other => {
                    return Err(anyhow::anyhow!("unknown argument: {other}"));
                }
            }
        }

        Ok(Self {
            config,
            storage_path,
            log_level,
        })
    }
}

fn print_help() {
    eprintln!(
        "causality-mcp {}\n\nUSAGE:\n  causality-mcp [--config <path>] [--storage-path <path>] [--log-level <level>]\n",
        env!("CARGO_PKG_VERSION")
    );
}

struct AppState {
    storage: Storage,
    engine: CausalEngine,
    ingest_cfg: IngestConfig,
    corr_cfg: CorrelationConfig,
    formats_cfg: FormatsConfig,
}

#[derive(Debug, Deserialize)]
struct FileConfig {
    #[serde(default)]
    ingest: FileIngest,
    #[serde(default)]
    storage: FileStorage,
    #[serde(default)]
    correlation: FileCorrelation,
    #[serde(default)]
    formats: FileFormats,
}

#[derive(Debug, Deserialize)]
struct FileIngest {
    #[serde(default = "default_max_line_bytes")]
    max_line_bytes: usize,
}

impl Default for FileIngest {
    fn default() -> Self {
        Self {
            max_line_bytes: default_max_line_bytes(),
        }
    }
}

fn default_max_line_bytes() -> usize {
    65_536
}

#[derive(Debug, Deserialize)]
struct FileStorage {
    #[serde(default = "default_storage_path")]
    path: String,
}

impl Default for FileStorage {
    fn default() -> Self {
        Self {
            path: default_storage_path(),
        }
    }
}

fn default_storage_path() -> String {
    ".causality-index".to_string()
}

#[derive(Debug, Deserialize)]
struct FileCorrelation {
    #[serde(default = "default_trace_fields")]
    trace_id_fields: Vec<String>,
    #[serde(default = "default_service_fields")]
    service_fields: Vec<String>,
    #[serde(default = "default_max_clock_skew_ms")]
    max_clock_skew_ms: i64,
}

impl Default for FileCorrelation {
    fn default() -> Self {
        Self {
            trace_id_fields: default_trace_fields(),
            service_fields: default_service_fields(),
            max_clock_skew_ms: default_max_clock_skew_ms(),
        }
    }
}

fn default_trace_fields() -> Vec<String> {
    vec![
        "trace_id".into(),
        "request_id".into(),
        "req_id".into(),
        "x-request-id".into(),
        "traceId".into(),
        "X-B3-TraceId".into(),
        "uber-trace-id".into(),
        "traceparent".into(),
    ]
}

fn default_service_fields() -> Vec<String> {
    vec![
        "service".into(),
        "app".into(),
        "source".into(),
        "component".into(),
        "logger".into(),
    ]
}

fn default_max_clock_skew_ms() -> i64 {
    500
}

#[derive(Debug, Deserialize, Default)]
struct FileFormats {
    #[serde(default)]
    custom: Option<FileCustomFormat>,
}

#[derive(Debug, Deserialize)]
struct FileCustomFormat {
    pattern: String,
    #[serde(default = "default_timestamp_format")]
    timestamp_format: String,
    #[serde(default)]
    detect_prefix: Option<String>,
}

fn default_timestamp_format() -> String {
    "%Y-%m-%d %H:%M:%S".to_string()
}

fn load_config(path: &Path) -> anyhow::Result<FileConfig> {
    if !path.exists() {
        return Ok(FileConfig {
            ingest: FileIngest {
                max_line_bytes: default_max_line_bytes(),
            },
            storage: FileStorage {
                path: default_storage_path(),
            },
            correlation: FileCorrelation {
                trace_id_fields: default_trace_fields(),
                service_fields: default_service_fields(),
                max_clock_skew_ms: default_max_clock_skew_ms(),
            },
            formats: FileFormats { custom: None },
        });
    }
    let raw = std::fs::read_to_string(path).with_context(|| "read config file failed")?;
    let cfg: FileConfig = toml::from_str(&raw).with_context(|| "parse config TOML failed")?;
    Ok(cfg)
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    id: Option<Value>,
    method: String,
    params: Option<Value>,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse<'a> {
    jsonrpc: &'a str,
    id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse()?;

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(args.log_level.clone()))
        .with_writer(std::io::stderr)
        .init();

    let file_cfg = load_config(&args.config)?;
    let storage_path = args
        .storage_path
        .unwrap_or_else(|| PathBuf::from(file_cfg.storage.path.clone()));

    let storage = Storage::open(&storage_path).map_err(anyhow::Error::msg)?;
    let engine = CausalEngine::new(EngineConfig {
        max_clock_skew_ms: file_cfg.correlation.max_clock_skew_ms,
    });

    let state = Arc::new(AppState {
        storage,
        engine,
        ingest_cfg: IngestConfig {
            max_line_bytes: file_cfg.ingest.max_line_bytes,
        },
        corr_cfg: CorrelationConfig {
            trace_id_fields: file_cfg.correlation.trace_id_fields,
            service_fields: file_cfg.correlation.service_fields,
        },
        formats_cfg: FormatsConfig {
            custom: file_cfg
                .formats
                .custom
                .map(|c| causality_mcp_ingest::CustomFormatConfig {
                    pattern: c.pattern,
                    timestamp_format: c.timestamp_format,
                    detect_prefix: c.detect_prefix,
                }),
        },
    });

    info!("causality-mcp started");
    accept_loop(state).await?;
    Ok(())
}

async fn accept_loop(state: Arc<AppState>) -> anyhow::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();

    let mut reader = io::BufReader::new(stdin).lines();
    let mut writer = io::BufWriter::new(stdout);

    while let Some(line) = reader.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let maybe_response = match serde_json::from_str::<JsonRpcRequest>(&line) {
            Ok(req) => {
                if req.id.is_none() {
                    None
                } else {
                    Some(handle_request(state.clone(), req).await)
                }
            }
            Err(e) => Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id: None,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: format!("parse error: {e}"),
                    data: None,
                }),
            }),
        };

        if let Some(response) = maybe_response {
            let json = serde_json::to_string(&response)?;
            writer.write_all(json.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

async fn handle_request(state: Arc<AppState>, req: JsonRpcRequest) -> JsonRpcResponse<'static> {
    let id = req.id.clone();
    if req.jsonrpc != "2.0" {
        return rpc_error(id, -32600, "invalid jsonrpc version", None);
    }

    let result = match req.method.as_str() {
        "initialize" => handle_initialize(req.params),
        "tools/list" => handle_tools_list(),
        "tools/call" => handle_tools_call(state, req.params).await,
        other => Err(CausalityError::Protocol(format!("unknown method: {other}"))),
    };

    match result {
        Ok(v) => JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(v),
            error: None,
        },
        Err(e) => {
            error!("{e}");
            rpc_error(id, -32000, &e.to_string(), None)
        }
    }
}

fn handle_initialize(_params: Option<Value>) -> Result<Value, CausalityError> {
    Ok(serde_json::json!({
        "protocolVersion": "2024-11-05",
        "serverInfo": { "name": "causality-mcp", "version": env!("CARGO_PKG_VERSION") },
        "capabilities": { "tools": {} }
    }))
}

fn detect_docker_command() -> String {
    if let Ok(env_cmd) = std::env::var("LOG_CAUSALITY_DOCKER_CMD") {
        if !env_cmd.trim().is_empty() {
            return env_cmd;
        }
    }
    #[cfg(windows)]
    {
        "docker.exe".to_string()
    }
    #[cfg(not(windows))]
    {
        "docker".to_string()
    }
}

fn handle_tools_list() -> Result<Value, CausalityError> {
    let tools = vec![
        serde_json::json!({
            "name": "ingest_logs",
            "description": "Scan and index log sources (files via glob). Call this first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string" },
                    "format": { "type": "string", "default": "auto" },
                    "since": { "type": "string" },
                    "service_field": { "type": "string", "default": "service" },
                    "trace_field": { "type": "string", "default": "trace_id" },
                    "docker_container": { "type": "string" },
                    "docker_path": { "type": "string" }
                },
                "required": []
            }
        }),
        serde_json::json!({
            "name": "discover_docker_logs",
            "description": "Discover likely log files inside a Docker container and preview their format.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "docker_container": { "type": "string" },
                    "roots": { "type": "array", "items": { "type": "string" } },
                    "limit": { "type": "integer", "default": 30 }
                },
                "required": ["docker_container"]
            }
        }),
        serde_json::json!({
            "name": "trace_request",
            "description": "Reconstruct the causal chain for a trace across services.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "trace_id": { "type": "string" },
                    "include_metadata": { "type": "boolean", "default": false }
                },
                "required": ["trace_id"]
            }
        }),
        serde_json::json!({
            "name": "find_root_cause",
            "description": "Walk the trace DAG backward from an error pattern to find likely root causes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "error_pattern": { "type": "string" },
                    "window_secs": { "type": "integer", "default": 60 },
                    "max_candidates": { "type": "integer", "default": 5 }
                },
                "required": ["error_pattern"]
            }
        }),
        serde_json::json!({
            "name": "correlate_services",
            "description": "Build a service dependency graph over a time range.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "time_from": { "type": "string" },
                    "time_to": { "type": "string" },
                    "min_calls": { "type": "integer", "default": 1 }
                },
                "required": ["time_from", "time_to"]
            }
        }),
        serde_json::json!({
            "name": "export_timeline",
            "description": "Export a trace timeline (markdown, csv, html).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "trace_id": { "type": "string" },
                    "format": { "type": "string", "default": "markdown" }
                },
                "required": ["trace_id"]
            }
        }),
    ];

    Ok(serde_json::json!({ "tools": tools }))
}

async fn handle_tools_call(
    state: Arc<AppState>,
    params: Option<Value>,
) -> Result<Value, CausalityError> {
    let params = params.ok_or_else(|| CausalityError::Protocol("missing params".into()))?;
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing params.name".into()))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));

    match name {
        "ingest_logs" => tool_ingest_logs(state, args).await,
        "discover_docker_logs" => tool_discover_docker_logs(args).await,
        "trace_request" => tool_trace_request(state, args).await,
        "find_root_cause" => tool_find_root_cause(state, args).await,
        "correlate_services" => tool_correlate_services(state, args).await,
        "export_timeline" => tool_export_timeline(state, args).await,
        other => Err(CausalityError::Protocol(format!("unknown tool: {other}"))),
    }
}

async fn tool_ingest_logs(state: Arc<AppState>, args: Value) -> Result<Value, CausalityError> {
    let format = args
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("auto");

    let since = match args.get("since").and_then(|v| v.as_str()) {
        Some(s) => Some(TimestampNs::from_rfc3339(s)?),
        None => None,
    };

    let mut corr = state.corr_cfg.clone();
    if let Some(trace_field) = args.get("trace_field").and_then(|v| v.as_str()) {
        corr.trace_id_fields = vec![trace_field.to_string()];
    }
    if let Some(service_field) = args.get("service_field").and_then(|v| v.as_str()) {
        corr.service_fields = vec![service_field.to_string()];
    }

    let result = if let Some(container) = args.get("docker_container").and_then(|v| v.as_str()) {
        let path = args
            .get("docker_path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| CausalityError::Protocol("missing docker_path".into()))?;

        let req = DockerIngestRequest {
            docker_command: detect_docker_command(),
            container: container.to_string(),
            path: path.to_string(),
        };
        causality_mcp_ingest::ingest_docker(
            &state.storage,
            &req,
            format,
            since,
            &state.ingest_cfg,
            &corr,
            &state.formats_cfg,
        )?
    } else {
        let source = args.get("source").and_then(|v| v.as_str()).ok_or_else(|| {
            CausalityError::Protocol("missing source (or docker_container+docker_path)".into())
        })?;

        causality_mcp_ingest::ingest_sources(
            &state.storage,
            source,
            format,
            since,
            &state.ingest_cfg,
            &corr,
            &state.formats_cfg,
        )?
    };

    Ok(tool_text(
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn tool_trace_request(state: Arc<AppState>, args: Value) -> Result<Value, CausalityError> {
    let trace_id = args
        .get("trace_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing trace_id".into()))?;
    let include_metadata = args
        .get("include_metadata")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut result = state.engine.trace_request(&state.storage, trace_id)?;
    if !include_metadata {
        for e in result.events.iter_mut() {
            e.fields.clear();
        }
    }
    Ok(tool_text(
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn tool_find_root_cause(state: Arc<AppState>, args: Value) -> Result<Value, CausalityError> {
    let error_pattern = args
        .get("error_pattern")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing error_pattern".into()))?;
    let window_secs = args
        .get("window_secs")
        .and_then(|v| v.as_i64())
        .unwrap_or(60);
    let max_candidates = args
        .get("max_candidates")
        .and_then(|v| v.as_u64())
        .unwrap_or(5) as usize;

    let result =
        state
            .engine
            .find_root_cause(&state.storage, error_pattern, window_secs, max_candidates)?;

    Ok(tool_text(
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn tool_discover_docker_logs(args: Value) -> Result<Value, CausalityError> {
    let container = args
        .get("docker_container")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing docker_container".into()))?;
    let roots = args.get("roots").and_then(|v| v.as_array()).map(|arr| {
        arr.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect::<Vec<_>>()
    });
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .map(|x| x as usize)
        .unwrap_or(30);

    let docker_cmd = detect_docker_command();
    let result = if let Some(roots) = roots.as_ref() {
        causality_mcp_ingest::discover_docker_logs(&docker_cmd, container, Some(roots), limit)?
    } else {
        causality_mcp_ingest::discover_docker_logs(&docker_cmd, container, None, limit)?
    };

    Ok(tool_text(
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn tool_correlate_services(
    state: Arc<AppState>,
    args: Value,
) -> Result<Value, CausalityError> {
    let time_from = args
        .get("time_from")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing time_from".into()))?;
    let time_to = args
        .get("time_to")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing time_to".into()))?;
    let min_calls = args.get("min_calls").and_then(|v| v.as_u64()).unwrap_or(1);

    let from = TimestampNs::from_rfc3339(time_from)?;
    let to = TimestampNs::from_rfc3339(time_to)?;

    let result = state
        .engine
        .correlate_services(&state.storage, from, to, min_calls)?;

    Ok(tool_text(
        serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".into()),
    ))
}

async fn tool_export_timeline(state: Arc<AppState>, args: Value) -> Result<Value, CausalityError> {
    let trace_id = args
        .get("trace_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| CausalityError::Protocol("missing trace_id".into()))?;
    let format = args
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("markdown");

    let out = state
        .engine
        .export_timeline(&state.storage, trace_id, format)?;
    Ok(tool_text(out))
}

fn tool_text(text: String) -> Value {
    serde_json::json!({
        "content": [
            { "type": "text", "text": text }
        ]
    })
}

fn rpc_error(
    id: Option<Value>,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> JsonRpcResponse<'static> {
    JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: message.to_string(),
            data,
        }),
    }
}
