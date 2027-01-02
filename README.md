# bd-provider

<img align="right" src="assets/repo-mark.svg" alt="Two transport endpoints with explicit request arrows" width="96" height="96">

Validate model profiles and transport local or explicit external requests.

Part of the [Baby Dragon](https://github.com/vesper-dynamics/baby-dragon) Rust project family.

A `Profile` comes from bytes, a file or `Profile::local`. None of them reads the environment or chooses a path. The caller decides whether a profile may use an external provider, and no later edit can change that. Separate transport entry points take `Packet` and `ExternalPacket`, and each request ends at its endpoint's deadline. Streaming decoders validate tool arguments before dispatch. HTTPS uses curl.

## Try it

Use Rust 1.100.1 on Linux. Keep local dependencies in sibling directories. Direct siblings — `bd-context`. Each sibling has its own lockfile and lists its dependencies in turn. The [project guide](https://github.com/vesper-dynamics/baby-dragon/blob/main/README.md) can print the complete checkout set.

```sh
cargo run --locked --example basic
cargo test --locked --all-features
./scripts/check
```

Read the [working example](examples/basic.rs), [architecture](docs/architecture.md) or [current checkpoint](HANDOFF.md). Run `cargo doc --locked --no-deps --all-features` for the public API.

## Contract

Keep workers on numeric loopback. Never pass local tool packets to HTTPS. Keep payload capture opt-in and separate from diagnostic counters. The replay feature is for tests only.

Failures are typed. `Error::Status` carries the HTTP status and a recognized cause, `Error::Deadline` an elapsed deadline and `Error::OutputLimit` a cut-off answer. Messages never contain provider text. An application adds advice in its own words.

### Operation budgets

Only loopback primaries accept an optional JSON object named operations.
Each of plan, file_plan, plan_retry and diagnostic may specify output_tokens
(64–32768) and optional reasoning_effort (none, minimal, low, medium or high).
An omitted effort inherits the endpoint setting. Only use an effort value
supported by the selected server and model. A cap can only lower the primary
allowance. The caller must explicitly request a retry endpoint after a
thinking cutoff. Without plan_retry or remaining time and at least 64
unallocated tokens, there is no second attempt. A retry is a fresh request
with its own input charge. Profile export preserves these fields.

## Diagnostic worker consent

An optional `"diagnostics": true` inside `evidence_worker` permits a host to send one direct measurement and its question to that local endpoint. It defaults to false. A worker remains restricted to numeric loopback. The setting is independent of journal message selection. A primary provider cannot declare it.
