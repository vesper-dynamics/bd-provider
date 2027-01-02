# Change history

## 0.6.0 · Unreleased

The public API uses types from bd-context 0.6. No name in this package changed, and neither did behavior.

## 0.5.0 · 2026-12-16 · unreleased

- Accept explicit diagnostic consent for a loopback worker. Preserve it through saves and clear it when the worker destination or model changes.

Derived from the tracked Weft source at `9ec77472c43c595b4a873b20128f6551098765f3`. Earlier history remains in the original repository.

Profile::from_json validates supplied bytes without reading ambient settings. Profile::load also supports Weft environment defaults. The caller controls cloud permission. Separate transport entry points take Packet and ExternalPacket. Streaming decoders validate tool arguments before dispatch. HTTPS uses curl.

Operation budgets live in src/settings/operations.rs. The agent owns retry eligibility. A derived endpoint carries the effective wire limits without modifying session settings.
