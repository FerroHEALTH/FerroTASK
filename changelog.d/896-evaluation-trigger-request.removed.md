- `POST /decision_trigger` and the `DECISION_TRIGGER` body. A request to
  `POST /evaluation` that names no module and carries a `context.trigger`
  evaluates every deployment the trigger binds and answers `200` with one
  `EVALUATION_ANSWER` per deployment.
