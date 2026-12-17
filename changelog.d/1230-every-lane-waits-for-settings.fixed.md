- At start, the scheduler, the journal publisher, the commit, recovery,
  dispatch and subscription delivery lanes wait for the replica's first
  read of the runtime settings, as the change lane and the CDR declaration
  reader do, and a stop while they wait ends them. While the settings
  cannot be served, a lane paces and bounds its rounds by the settings
  schema's defaults, and the commit lane refuses `cdr` settings that form
  no retry backoff.
