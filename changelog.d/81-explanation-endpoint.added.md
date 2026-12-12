- `GET /decision_record/{uid}` explains one decision record by
  reference under the caller's access (GDPR Art 15(1)(h) and Art 22). It
  answers the module and its digest, the engine, the instant, each input by
  composition version, entry position and digest, each requirement's state
  and exclusions counted by reason, the rule and table outcomes, the outputs
  by name and state, and the actions and cards, with no value. A record of
  an EHR the caller does not read answers `404` (`B-NOT-FOUND`), and an id
  from a restore's lost window answers `410` (`B-LOST-IN-RESTORE`) with the
  restore point.
