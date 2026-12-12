- The commit lane now re-runs an unattended score's run-time checks before
  each write: the grant, retirement, halts, both ceilings, the switch and the
  CDR's declaration. A score whose authorisation ended after its intent is
  held with the refusal class `unauthorised`. It is never written, and its
  act record joins no decision record.
