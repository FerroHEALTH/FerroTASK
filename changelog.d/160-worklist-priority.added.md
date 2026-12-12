- An A2b `worklist_priority` output sets its `task priority` code on every open
  task execution of the evaluated subject through `set_priority` with `source`
  `service`, only when the grant on the program, both ceilings, the switch, the
  CDR's declaration and every input allow it, and records the priority each
  task held before in the `worklist_priority` row (`ferrotask_server::priority`).
  Once a retirement, a lapse, a halt, a lowered ceiling, the switch turned off
  or a lost declaration ends that authorisation, each act is reverted in its
  own transaction to the priority before it, with a `priority_set` event and a
  `revert` row naming the cause, after the change and on every scheduler tick;
  a clinician's priority since the act stays. A clinician's reset pins a task
  until a clinician clears the pin, each journalled.
