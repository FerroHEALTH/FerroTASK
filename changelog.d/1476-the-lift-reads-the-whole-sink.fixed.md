- Safe mode is left only when a server has read the whole journal sink, to the
  last entry it holds at that moment, the journal in it verifies, and every erasure in it is in force in the
  store. Before, safe mode could be lifted while a patient erased since the
  backup could be read again.
- In safe mode the server reads the whole sink by itself, and
  `ferrotask restore-report` says to which entry or why the lift is refused. The
  lift reads the sink's last entry alone, so a large sink no longer ends it with
  a `503`.
- A server that finds the sink empty, or without an entry the store published,
  enters safe mode.
- `ferrotask journal accept-gap` is the one way past a lost sink or an entry that
  does not verify. It takes a name, which nothing verifies, and a reason, and
  the journal and the restore report keep both. It closes the gap also when the
  store lacks an entry an earlier replay refused, and names that entry.
- `ferrotask erasure replay` needs `[keys] journal_certificates_file`, and queues
  every erasure in the sink whose patient the store can still read.
- The store's tables changed in place: a database made by an earlier version is
  created again.
