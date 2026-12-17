- At start, the change lane and the CDR declaration reader wait for the
  replica's first read of the runtime settings. The change lane's first
  round then reads the change feed as the reader the `cdr` setting names,
  where it fell back to the AQL poll and waited two poll intervals, and the
  declaration reader asks the CDR the settings name, where A2b stayed
  suspended for a capability interval.
