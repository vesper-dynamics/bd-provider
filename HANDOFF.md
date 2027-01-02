# bd-provider · handoff

Updated 2027-01-02.

## True now

- Validates model profiles and carries local or explicitly external requests.
- Operation budgets live in `src/settings/operations.rs`. The agent decides retries.
- Editing a model or destination resets its diagnostics.
- The transport enforces each endpoint's deadline and reports typed errors.
- `Profile` fields are private, so no edit can bypass the external permission.

## Broken or untested

- No live model or real local server has been tried on this revision.

## Next

- Exercise loopback TLS, cancellation, invalid streaming frames and a real local
  server. Keep request types independent of Weft.
