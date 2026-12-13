- The commit lane claims its points by lease in a short transaction, calls
  the CDR with no transaction open and records each outcome in a
  transaction that holds the lease, attempting up to the `cdr` setting's new
  `commit_in_flight` (8 by default, at most 64) points side by side per
  replica. A replica that dies mid-call leaves its points to the next claim
  once the two-minute lease ends; exactly-once still rests on the commit
  key the CDR is asked for before every write.
