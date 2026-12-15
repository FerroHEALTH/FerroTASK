- The operator console, the `ferrotask-console` binary on FerroUI with
  sign-in through `ferrohealth-session`. An operator lists the work plan
  executions, reads one with its plans, items and history, proposes,
  approves, refuses and withdraws settings changes, names the operator role
  at first start, and sets and lifts halts and releases or discards held
  commit points. The operator also reads the artefacts with their approvals,
  grants and load report, the deployments with the automation policy in
  force, the work queues with the scheduler's health, the acceptance and
  override rates per decision module, and the audit of operator actions.
  Each call carries the operator's own token, so the server checks every
  scope and role; no page shows a patient name, identifier, EHR id or
  clinical value, or an error body of the server's. The halt and settings
  change documents move to `ferrotask-operator-api`, which the server and
  the console share.
