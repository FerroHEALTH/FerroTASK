- An external scheduling system reports an appointment to an execution
  through `POST /work_plan_execution/{uid}/notification` with the kind
  `appointment_set`, `appointment_moved` or `appointment_cancelled` and an
  `appointment` member (its `OBJECT_REF`, `start` and `end`). The
  `APPOINTMENT_EVENT`s that name the appointment arm at its point, move with
  it and are disarmed when it is cancelled. A timer already claimed or fired
  is left as it is, and an item reached later arms at the reported point.
