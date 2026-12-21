# MARIN BOT Benchmarks

Lightweight, zero-extra-dependency Rust benchmarks for hot internal paths:

- `crates/queue/benches/queue_bench.rs` — pushing, shuffling, paginating, and deduplicating 1,000-track guild queues.
- `crates/providers/benches/parser_bench.rs` — URL/query classification, ISO-8601 duration parsing, and SSRF URL validation.

## Running Benchmarks

```powershell
cargo bench --workspace
```

On Linux VPS deployments:

```bash
cargo bench --workspace
```

See [docs/TESTING.md](../docs/TESTING.md) for real measured results recorded from this workspace.
