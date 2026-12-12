- The approval, grant and artefact lifecycle routes of the REST API, each
  step one transaction with its signed journal entry that the journal
  replay applies again: `POST /approvals/{content_hash}/$approve` records
  the action classes a clinical approver confirms against what the artefact
  carries, refusing its uploader and its authors, and
  `POST /approvals/{content_hash}/$retire` retires it; `POST /grants`
  enables an A2b grant through the engine's checks and
  `POST /grants/{grant_id}/$withdraw` withdraws it, so the grant no longer
  acts and every A2b priority set under it reverts; `GET /approvals` and
  `GET /grants` list them. `POST /artefacts` also loads a CDS 3.0.0
  decision module by every load check against the OPTs it pins, a
  definition's decision calls resolve against the stored modules,
  `GET /artefacts` lists the stored artefacts,
  `GET /artefacts/{content_hash}/report` answers the automation policy's
  load report and `POST /artefacts/{content_hash}/$lifecycle` makes the
  PROC 2.0.0 draft's `set_lifecycle_state` move.
