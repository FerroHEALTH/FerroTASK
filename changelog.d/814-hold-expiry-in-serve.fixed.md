- `serve`'s scheduler ends each hold whose `hold_until` has passed with its
  `hold_expired` event and applies the hold's outcome to the held task, as
  the PROC 2.0.0 draft's `HOLD` ends by expiry. A global halt, the halt of
  the execution's artefact, safe mode and a suspended execution hold a hold
  as they hold a timer, and replicas end each hold once.
