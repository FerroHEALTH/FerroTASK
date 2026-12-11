- After a restore, `serve` recomputes the timers of every execution not
  ended from its state, once per safe mode, after it records the tasks the
  CDR shows done in the lost window. Each due instant is derived again from
  the execution's definition, its live scopes and the instant each record
  was reached, in place of the restored `timer` rows, so no timer of a
  scope left in the lost window is armed again. The timers fire only after
  the lift. `ferrotask restore-report` states how many executions it read
  and how many timers it armed.
