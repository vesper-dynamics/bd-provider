# Working on bd-provider

Validate model profiles and transport local or explicit external requests.

Follow the [shared rules](../baby-dragon/AGENTS.md). [HANDOFF.md](HANDOFF.md) says what is true now.

**Start in** [src/settings.rs](src/settings.rs) and [tests/profile.rs](tests/profile.rs); [ownership](docs/architecture.md).

**Rules here**

- Keep workers on numeric loopback. Never pass local tool packets to HTTPS.
- Keep payload capture opt-in and separate from diagnostic counters.
- The replay feature is for tests only.
