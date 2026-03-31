# Contributing
Thanks for your interest in contributing to `causality-mcp`. This document covers everything you need to get started.

---

## Ways to contribute

- **New log format parsers** — if your log format is not supported, adding a parser is the highest-value contribution and a self-contained scope of work
- **Bug reports** — open an issue with a minimal reproducing log snippet
- **Performance improvements** — benchmarks live in `benches/`; PRs must include before/after numbers
- **Documentation** — architecture docs, inline docs, examples
- **New MCP tools** — discuss first in an issue before implementing

---

## Development setup

### Requirements

- Rust 1.94 — install via [rustup](https://rustup.rs)
- No other system dependencies (sled is pure Rust, no C)

```bash
git clone https://github.com/j4flmao/log-causality-mcp
cd causality-mcp

# Build all crates
cargo build

# Run all tests
cargo test

# Run benchmarks
cargo bench

# Lint
cargo clippy -- -D warnings

# Format check
cargo fmt --check
```

### Running locally against real logs

```bash
cargo run -p causality-mcp-server -- --help
```

The server prints JSON-RPC messages to stderr (not stdout, which is reserved for the MCP transport). You can send test requests manually:

```bash
echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}}}' \
  | cargo run -p causality-mcp-server 2>/dev/null
```

---

## Adding a log format parser

This is the most common contribution. Here is the complete process.

### 1. Add a test fixture

Create a file in `tests/fixtures/formats/` named `your_format.log` with at least 20 representative lines. Include edge cases: missing fields, non-ASCII characters, long lines, lines with embedded quotes.

### 2. Write the parser

Log format parsers live in `crates/ingest/src/parsers/`. Create `your_format.rs`:

```rust
use logos::Logos;
use nom::{IResult, bytes::complete::take_while1, combinator::opt};
use crate::types::{ParsedEvent, Timestamp, Level};

// Step 1: Define tokens with logos
#[derive(Logos, Debug, PartialEq)]
enum Token<'src> {
    #[regex(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}")]
    Timestamp(&'src str),

    #[regex(r"[A-Z]+", |lex| lex.slice())]
    Level(&'src str),

    // ... other tokens
    
    #[error]
    #[regex(r"[ \t]+", logos::skip)]
    Error,
}

// Step 2: Write the nom parser
pub fn parse_line(input: &str) -> IResult<&str, ParsedEvent<'_>> {
    let (input, timestamp) = parse_timestamp(input)?;
    let (input, level) = parse_level(input)?;
    let (input, trace_id) = opt(parse_trace_id)(input)?;
    let (input, message) = take_while1(|c| c != '\n')(input)?;

    Ok((input, ParsedEvent {
        timestamp,
        service: "",      // filled by the ingest coordinator from filename or field
        trace_id,
        level,
        message,
        fields: SmallVec::new(),
    }))
}

// Step 3: Implement the Format trait
pub struct YourFormat;

impl super::Format for YourFormat {
    fn name(&self) -> &'static str { "your_format" }
    
    fn detect(&self, sample: &[u8]) -> bool {
        // Return true if this format recognizes the first few lines
        // Be specific — false positives hurt auto-detection
        sample.starts_with(b"YOUR_FORMAT_PREFIX")
    }
    
    fn parse_line<'src>(&self, line: &'src str) -> Result<ParsedEvent<'src>, ParseError> {
        parse_line(line)
            .map(|(_, event)| event)
            .map_err(|e| ParseError::NomError(e.to_string()))
    }
}
```

### 3. Register the format

In `crates/ingest/src/parsers/mod.rs`, add your parser to the format registry:

```rust
pub fn all_formats() -> Vec<Box<dyn Format>> {
    vec![
        Box::new(json::JsonFormat),
        Box::new(logfmt::LogfmtFormat),
        Box::new(nginx::NginxFormat),
        Box::new(clf::ClfFormat),
        Box::new(your_format::YourFormat),   // add here
    ]
}
```

### 4. Write tests

In `crates/ingest/src/parsers/your_format.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_line() {
        let line = "YOUR_FORMAT_PREFIX 2024-01-01T14:32:00 ERROR trace=abc msg=\"something failed\"";
        let event = parse_line(line).unwrap().1;
        assert_eq!(event.level, Level::Error);
        assert_eq!(event.trace_id, Some("abc"));
        assert!(event.message.contains("failed"));
    }

    #[test]
    fn handles_missing_trace_id() {
        // ...
    }

    #[test]
    fn handles_non_ascii_message() {
        // ...
    }
}
```

And an integration test in `tests/` that runs the full ingest pipeline against your fixture file and asserts event counts and field values.

### 5. Document the format

Add a row to the formats table in [FORMATS.md](FORMATS.md) with an example line.

---

## Pull request checklist

Before submitting:

- [ ] `cargo test` passes with no failures
- [ ] `cargo clippy -- -D warnings` produces no warnings
- [ ] `cargo fmt` has been run (or `cargo fmt --check` passes)
- [ ] New public items have doc comments (`///`)
- [ ] If adding a parser: fixture file + unit tests + integration test included
- [ ] If changing performance-sensitive code: benchmark numbers included in PR description
- [ ] CHANGELOG.md updated under `[Unreleased]`

---

## Code style

Follow the existing codebase. A few specifics:

**Error handling:** All fallible functions return `Result<T, CausalityError>`. No `.unwrap()` in library code. Use `?` for propagation. Use `thiserror` for new error variants, not `anyhow` (anyhow is acceptable in `mcp-server/src/main.rs` only).

**Lifetimes:** Name lifetime parameters after what they represent — `'src` for references into source log data, `'graph` for references into a petgraph. Avoid `'a`, `'b` except in trivial one-liner functions.

**Comments:** Explain *why*, not *what*. If the code is obvious, no comment is better than a redundant one. If you made a non-obvious decision, write a sentence explaining the trade-off.

**Performance:** Benchmark before claiming something is faster. If a change makes code simpler but is the same speed, that's good. If it makes code faster but significantly harder to read, open an issue to discuss it first.

---

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```
feat(ingest): add ELF Common Log Format parser

Supports standard Apache/nginx access logs with optional combined fields.
Detects automatically via the IP address prefix heuristic.

Closes #42
```

Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `chore`.

Scope is the crate name: `ingest`, `storage`, `causal-engine`, `mcp-server`, `types`.

---

## Reporting bugs

Open a GitHub issue. Include:

1. A minimal log snippet that triggers the bug (truncate to the shortest example that still fails)
2. The exact command you ran
3. The output you got
4. The output you expected

If the log data is sensitive, a synthetic example that reproduces the same parse structure is fine.

---

## Design discussions

Open a GitHub Discussion (not an issue) for questions about:

- Whether a new feature fits the project scope
- Alternative approaches to an architectural decision
- Anything you want feedback on before writing code

---

## License

By contributing, you agree that your contributions will be licensed under the MIT License.
