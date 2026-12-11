- The AQL poller, the portable baseline of change detection: FerroTASK
  registers one stored query over `commit_audit/time_committed` and runs it
  from its own poll position, under a token for that query and the templates
  the deployments watch. It runs where no change feed reader is set, where the
  feed has no grant for the reader, and after the feed pruned events past
  FerroTASK's position, when it reads the lost window again.
