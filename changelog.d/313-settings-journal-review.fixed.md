- A refused settings row and its journal entry name the refuser. The
  settings migration reads each group's current row again under the
  settings write lock, so a row approved after the plan is migrated in its
  turn and never overwritten. A journal append refuses a store whose
  cluster identity changed since the last control-plane commit, and the
  change enters safe mode with its signed entry. The signer and privacy
  roles read the journal outbox and set its published mark, and the store
  health reports a migration this build does not carry or one that
  changed.
