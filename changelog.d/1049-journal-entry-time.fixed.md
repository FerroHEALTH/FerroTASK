- Every control-plane journal entry names the time its change was made,
  `made_at`, by the database clock, as RFC 3339 in UTC with six fractional
  digits, inside the signed frame. A replay and the journal chain check
  refuse an entry without it, and `GET /ferrotask/operator/v1/operator_action`
  shows it on each action. A journal written before this release does not
  read and its store is recreated.
