# Docker Test Server: How to Run (English)

This directory contains two Docker workflows:

- `Dockerfile`: a local log fixture container (multiple formats under `/var/log/app`)
- `Dockerfile.test2`: a “mirror” container that copies (tails) log files from a remote server into `/var/log/remote`

## 1) Local Fixture Container (`Dockerfile`)

Build:

```bash
docker build -t log-test-server -f docker/test-server/Dockerfile .
```

Run:

```bash
docker run -d --name log-test-server --rm log-test-server
```

What it contains:

- Log files under `/var/log/app/` (JSON/NDJSON, logfmt, nginx/CLF-like, edge cases)

Quick check:

```bash
docker exec -it log-test-server sh -lc "ls -la /var/log/app && echo '---' && head -n 3 /var/log/app/json.log"
```

## 2) Remote Server Log Mirror Container (`Dockerfile.test2`)

This container connects to your remote server and mirrors selected log files into:

- `/var/log/remote/index.txt` (hash -> remote path)
- `/var/log/remote/*.log` (mirrored contents; tail of each remote file)

Build:

```bash
docker build -t log-causality-test2 -f docker/test-server/Dockerfile.test2 .
```

Run (Windows PowerShell example):

```powershell
docker run -d --name log-causality-test2 --rm `
  -e SSH_HOST=203.0.113.10 `
  -e SSH_USER=root `
  -e SSH_PORT=22 `
  -e SSH_IDENTITY_FILE=/keys/id_ed25519 `
  -e SSH_ROOTS="/var/log /opt /srv/logs /app/logs" `
  -e SSH_LIMIT=500 `
  -e SSH_INTERVAL_SECS=10 `
  -v "C:\path\to\id_ed25519:/keys/id_ed25519:ro" `
  log-causality-test2
```

Verify mirrored output:

```bash
docker exec -it log-causality-test2 sh -lc "wc -l /var/log/remote/index.txt; head -n 30 /var/log/remote/index.txt"
```

Notes:

- The private key must be readable and not require interactive input (no passphrase), because the container runs in batch mode.
- If you want more files mirrored, increase `SSH_LIMIT` and/or add more roots in `SSH_ROOTS`.

## 3) Using with the MCP Server (Docker-only)

The MCP server runs `docker exec` locally. On Windows, set an explicit docker executable path in Claude Desktop config:

- `LOG_CAUSALITY_DOCKER_CMD = C:\Program Files\Docker\Docker\resources\bin\docker.exe` (sample path)

### A) Discover logs in a container

```json
{
  "name": "discover_docker_logs",
  "arguments": {
    "docker_container": "log-test-server",
    "roots": ["/var/log", "/var/log/app", "/logs", "/app/logs"],
    "limit": 200
  }
}
```

### B) Ingest logs from a container

Fixture container:

```json
{
  "name": "ingest_logs",
  "arguments": {
    "docker_container": "log-test-server",
    "docker_path": "/var/log/app/*.log",
    "format": "auto"
  }
}
```

Mirror container:

```json
{
  "name": "ingest_logs",
  "arguments": {
    "docker_container": "log-causality-test2",
    "docker_path": "/var/log/remote/*.log",
    "format": "auto"
  }
}
```
