- The decision service of the CDS binding: `POST /decision_trigger`
  evaluates, for the EHR `openehr-ehr-id` names, every deployment whose `TRIGGER_BINDING` matches a
  `DECISION_TRIGGER` and answers a `DECISION_TRIGGER_RESULT`,
  `GET /decision_service` lists one `DECISION_SERVICE_DESCRIPTOR` per
  deployment that binds a trigger, and
  `POST /decision_record/{uid}/feedback` records a `CARD_FEEDBACK` on
  the result, refusing a card the result did not emit with `B-CARD`. An
  `EVALUATION_REQUEST` carries the compositions being edited in
  `context.draft_compositions`, canonical or FLAT under
  `openehr-template-id`: each joins the retrieve in place of the version it
  edits, its rows name it by `INPUT_RECORD.draft_index`, a draft of another
  EHR or not valid against its template is refused with `R-DRAFT`, and a
  result that read one is no basis of an unattended act (`A-INPUTS`). The
  request's `requested_by` is the caller. A deployment of a decision module
  names its `triggers` and its card `language` in its settings in place of
  `hooks`.
