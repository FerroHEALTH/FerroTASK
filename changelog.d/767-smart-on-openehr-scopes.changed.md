- The REST API takes SMART on openEHR scopes in place of the
  `__ferrotask.<group>.read` and `.write` pairs. Each route needs a scope
  `<compartment>/<family>-<id>.<permissions>` of the drafts' families
  `plan-`, `execution-`, `task-`, `module-`, `evaluation-` and `admin-`,
  whose id pattern is matched against the definition or module the route
  names or the record it touches, so `user/task-org.example::*.u` moves only
  the tasks of `org.example` definitions. A `patient/` scope counts only for
  the issuer `[credentials.onward]` exchanges at the CDR, and then only on a
  record of its `ehrId`; a bare `system/execution-*` or `system/task-*`
  counts only for a client the `systems` setting names. A token without the
  scope a record needs answers `403` (`P-FORBIDDEN` or `B-FORBIDDEN`).
  `ferrohealth-smart` moves to 0.43.0 with its `openehr` feature.
