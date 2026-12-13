- The lost-window reconciliation after a restore and the commit key lookup
  read every page of their queries in a fixed order, and a `QUERY_CALL`
  whose stored query selects a whole page of rows (1,000) is refused, so
  no CDR read takes a partial result for the whole.
