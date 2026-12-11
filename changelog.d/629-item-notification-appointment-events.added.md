- The events an item waits for that are no timers (PROC 2.0.0 draft,
  "Events"). An `ITEM_EVENT` occurs when the most recent execution of its
  item in the same task plan execution enters one of its states while the
  waiting item is open, and occurs at arming when that execution already
  is in one. The `notify` operation makes every armed
  `NOTIFICATION_EVENT` of its kind occur whose `from` admits the poster.
  It is refused when no such event admits the poster, and a notification
  that arrives before its item is reached is recorded and satisfies no
  later wait. An `APPOINTMENT_EVENT` is armed again at the new instant
  when the scheduling system moves the appointment. The E20, E21 and E27
  conformance cases replace their pending lines.
