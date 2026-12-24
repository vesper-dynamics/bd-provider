# bd-provider checkpoint · 2026-12-16

**Development branch.** Validate model profiles and transport local or explicit external requests.

Read [src/settings.rs](src/settings.rs) and [tests/profile.rs](tests/profile.rs) for the current contract. Use `./scripts/check` for formatting, type checks, Clippy, tests, Rustdoc and the example. The ecosystem [verification record](../baby-dragon/HANDOFF.md) distinguishes exercised paths from pending work.

Read [settings.rs](src/settings.rs) and [profile tests](tests/profile.rs) for worker opt-in and round trips. Verify model and destination edits reset diagnostics.

**Next investigation.** Exercise loopback TLS, cancellation, invalid streaming frames and a real local server on a network-capable host. Keep request types independent of the Weft executable.

Operation budgets live in src/settings/operations.rs. The agent owns retry eligibility. A derived endpoint carries the effective wire limits without modifying session settings.
