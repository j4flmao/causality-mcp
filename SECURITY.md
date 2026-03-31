# Security Policy

## Supported versions

| Version | Supported |
|---------|-----------|
| 0.1.x   | Yes       |

## Reporting a vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities.

Send a report to **security@yourdomain.com** with:

- A description of the vulnerability
- Steps to reproduce
- The potential impact

You will receive an acknowledgement within 48 hours and a resolution timeline within 7 days.

## Scope

This project processes log files from the local filesystem. It does not make outbound network connections. The primary security concerns are:

- **Path traversal** — glob patterns in `ingest_logs` must not escape the configured `--log-dir`
- **Malicious log content** — crafted log lines must not cause panics or unsafe memory access
- **Denial of service** — extremely large log files or deeply nested causal chains must not exhaust memory or stack

Out of scope: vulnerabilities in transitive dependencies (report those upstream), issues requiring physical access to the machine, or issues requiring the attacker to already control the MCP client.
