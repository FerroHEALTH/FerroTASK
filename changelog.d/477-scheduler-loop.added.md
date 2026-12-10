- `serve` runs a scheduler loop on every replica. Each tick rereads the
  runtime settings, runs the journal check, and fires the timers due by the
  database clock, each exactly once across replicas. No timer fires in safe
  mode, and a halt holds the timers of its artefact. On shutdown the loop
  finishes the firing in hand within `server.shutdown_timeout` and claims
  nothing more.
