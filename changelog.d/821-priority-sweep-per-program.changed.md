- The A2b priority sweep, which runs on every scheduler tick, now reads
  the grant, the halts and the ceilings once per program instead of once
  per applied priority, so its idle cost no longer grows with the number of
  prioritised tasks.
