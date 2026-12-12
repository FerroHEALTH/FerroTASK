- Activation evaluates the definition's `WORK_PLAN.timeline_origin` over
  the execution's context values and arms every relative timer against it,
  in place of the activation time. A date and time with no offset is placed
  in the execution's zone, an origin set by `update_execution` before
  activation is kept, and an origin that is unknown, of another type or no
  instant refuses the activation. A context variable of a BASE date, time,
  date and time or duration type now takes its value as its ISO 8601 text.
