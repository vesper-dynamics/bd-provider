# Working on bd-provider

Validate model profiles and transport local or explicit external requests.

1. Check `git status -sb`, recent commits and [HANDOFF.md](HANDOFF.md). Preserve local work.
2. Start in [src/settings.rs](src/settings.rs) and [tests/profile.rs](tests/profile.rs). Read [ownership](docs/architecture.md) when the change touches another subsystem. Keep requests narrow and examples synthetic.
3. Keep workers on numeric loopback. Never pass local tool packets to HTTPS. Keep payload capture opt-in and separate from diagnostic counters. The replay feature is for tests only.
4. Keep modules focused. Use a `//!` ownership header, Rustdoc for public APIs, blank lines between decisions and comments explaining constraints or unusual behavior. Format with Rustfmt.
5. Run `./scripts/check`. Check callers for changed behavior and document any missed coverage. Never collect credentials, personal logs or session material as test data.
6. Review the staged diff. Include `Agent:` and `Requested-by:` trailers on each commit. Keep commits local unless publishing is explicitly requested.

Next design question — Exercise loopback TLS, cancellation, invalid streaming frames and a real local server on a network-capable host. Keep request types independent of the Weft executable.
