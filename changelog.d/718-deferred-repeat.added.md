- A sequential repeat whose `until_condition` is unknown when an iteration
  ends is recorded as deferred, and its repeated item stays open in its
  group. A re-read of a variable the condition reads evaluates it again:
  `True` ends the repeat, `False` or an absent-driven result starts the next
  iteration, and unknown keeps it deferred. The item's timeout ends the
  deferral, and an `until` that occurs while the next iteration waits at its
  gate keeps that iteration from starting.
