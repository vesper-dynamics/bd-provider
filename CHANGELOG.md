# Change history

## 0.7.0 · Unreleased

Typed failures, a profile that enforces its own rules, and no knowledge of Weft's commands or environment. The transport now enforces the endpoint's deadline, which was previously left to each caller. Wire bytes, profile files and trace records are unchanged. There are no compatibility aliases.

| 0.6 | 0.7 |
| --- | --- |
| `anyhow::Result` | `Result<T, Error>` |
| `error.is::<OutputLimit>()` | `Error::OutputLimit`, through `Error::cause()` |
| message text with an HTTP status | `Error::Status { status, problem }` |
| a caller's own timeout | `Error::Deadline` |
| `Profile::{primary, worker}` fields | `primary()`, `worker()`, `set_model`, `set_worker`, `clear_worker` |
| `Profile::{names, choices}` | `endpoints()` |
| `Profile::update("add …" \| "use …" \| "remove …")` | `add`, `activate`, `remove` |
| `Profile::list()` | format `endpoints()`, `active()` and `allows_external()` |
| `Profile::load(Option<&Path>, allow)` | `load(&Path, allow)`, or `Profile::local(port, allow)` |
| `settings::default_path`, `WEFT_MODEL`, `WEFT_PORT` | owned by Weft |
| `set_field(worker: bool, key: &str, text)` | `set_field(Slot, EndpointField, text)` |
| `add_worker` | `set_worker` |
| `Endpoint::external()` | `is_external()` |
| `settings::valid_model` | `is_valid_model` |
| `Call::finish`, `Call::finish_err` | `Call::finish(&result)` |

## 0.6.0 · Unreleased

The public API uses types from bd-context 0.6. No name in this package changed, and neither did behavior.

## 0.5.0 · 2026-12-16 · unreleased

- Accept explicit diagnostic consent for a loopback worker. Preserve it through saves and clear it when the worker destination or model changes.

Derived from the tracked Weft source at `9ec77472c43c595b4a873b20128f6551098765f3`. Earlier history remains in the original repository.

Profile::from_json validates supplied bytes without reading ambient settings. Profile::load also supports Weft environment defaults. The caller controls cloud permission. Separate transport entry points take Packet and ExternalPacket. Streaming decoders validate tool arguments before dispatch. HTTPS uses curl.

Operation budgets live in src/settings/operations.rs. The agent owns retry eligibility. A derived endpoint carries the effective wire limits without modifying session settings.
