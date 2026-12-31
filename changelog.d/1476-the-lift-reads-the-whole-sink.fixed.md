- Safe mode is left only when the server has read the whole journal sink at that
  moment, the journal in it verifies, and every erasure in it is in force in the
  store. Before, safe mode could be lifted while a patient erased since the
  backup could be read again.
- A server that finds the sink empty, or without an entry the store published,
  enters safe mode.
- `ferrotask journal accept-gap` is the one way past a lost sink or an entry that
  does not verify. It takes a name, which nothing verifies, and a reason, and
  the journal and the restore report keep both.
- `ferrotask erasure replay` needs `[keys] journal_certificates_file`, and queues
  every erasure in the sink whose patient the store can still read.
- The store's tables changed in place: a database made by an earlier version is
  created again.
