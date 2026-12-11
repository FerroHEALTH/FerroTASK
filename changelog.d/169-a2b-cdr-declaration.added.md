- A2b runs only against a CDR that declares
  `ferroehr-restriction-binds-system` in its SMART discovery document. The
  server starts with A2b suspended, reads the declaration under the service
  identity at once and every `capability_interval_seconds`, and while it is
  unread or missing every A2b action becomes an A2a proposal and the
  `cdr_declaration` readiness indicator says why. Turning
  `unattended_clinical` on is refused against a CDR that answered without
  the declaration.
