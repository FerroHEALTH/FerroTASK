- The operator API reads what the console shows beside the instances:
  `GET /deployment` lists the deployments at their latest version with the
  automation ceiling in force, `GET /queue` counts the commit points, the
  dispatch lane, the event deliveries and the journal outbox and reports the
  scheduler's armed, overdue and firing timers, `GET /acceptance_rate` counts
  the cards each decision module issued and the feedback that accepted or
  overrode them, and `GET /operator_action` pages the signed journal's
  entries with the person who took each step. Each needs
  `user/admin-operator.r` and the operator role and carries no patient
  identifier, clinical value, subject key, reason or CDR error body. The
  artefact listing, approval records and load report of the REST API are
  typed in `ferrotask-operator-api`, and the load report always carries its
  `outputs`, `dispatches`, `a2b` and `refusals` members.
