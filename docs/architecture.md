# Inference providers ownership

A `Profile` comes from bytes, a file or `Profile::local`. None of them reads the environment or chooses a path. The caller decides whether a profile may use an external provider, and no later edit can change that. Separate transport entry points take `Packet` and `ExternalPacket`, and each request ends at its endpoint's deadline. Streaming decoders validate tool arguments before dispatch. HTTPS uses curl.

## Invariant

Keep workers on numeric loopback. Never pass local tool packets to HTTPS. Keep payload capture opt-in and separate from diagnostic counters. The replay feature is for tests only.

An application owns its default paths, environment variables, command grammar and advice.

## Change one behavior

Start with [src/settings.rs](../src/settings.rs). Reproduce it in [tests/profile.rs](../tests/profile.rs) before changing the implementation. Run `cargo run --locked --example basic` for a small working example.

Direct sibling dependencies in the manifest — `bd-context`. Other packages resolve through Cargo.lock.

## Diagnostic worker consent

[Profile export and edits](../src/settings/profiles.rs) retain explicit diagnostic consent for the same endpoint. Changing its model or URL through the editor clears consent. A fresh worker starts with diagnostics disabled. The calling application decides which authorized request to send and limits the deadline.
