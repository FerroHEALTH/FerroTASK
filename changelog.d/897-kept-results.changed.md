- The evaluation service keeps a result only when its request sets `record`,
  when it emits a card or an action, or when an output of it is committed or
  proposed without a person, and `POST /evaluation` answers any other result
  `200` with no `Location` (CDS 3.0.0 draft master10, "Kept results and
  decision records"). A plan's decision call with a `result_variable` sets
  `record`.
- `GET /decision_record/{uid}` answers the result's `DECISION_RECORD`: its
  result, subject and module, the card feedback by either transport and its
  unattended acts. The value-free explanation is
  `GET /evaluation/{uid}?view=explanation`, the result without its
  parameters, supplied inputs, output values and anchor times.
- A CDS Hooks feedback item is recorded as the `CARD_FEEDBACK` it reads as,
  so a decision record holds the feedback of both transports in one form.
