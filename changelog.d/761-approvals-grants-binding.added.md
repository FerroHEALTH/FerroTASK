- The approvals, A2b grants and artefact lifecycle on the REST API, as
  records about an artefact under its path. `POST
  /definition/{proc,cds}/{id}/approval` approves a draft artefact with
  the action classes the clinical approver confirms, `POST
  .../retirement` retires it and keeps it readable, and `GET
  .../approval` lists the rows. `POST /definition/cds/{id}/automation_grant`
  enables an A2b grant, `GET` lists and reads them, and `DELETE
  .../automation_grant/{grant}` under `If-Match` withdraws one with its
  reason in `openehr-audit-details`. `POST /definition/cds` loads a
  decision module by every CDS 3.0.0 load check, a published one only
  under the deployment's `[[keys.module_trust]]` keys, `GET
  /definition/{proc,cds}` lists the artefacts, `GET .../load_report`
  reads the automation policy's report, and `PUT
  /definition/proc/{id}/lifecycle_state` moves a definition under
  `If-Match`. A refusal of the automation policy answers `P-POLICY`.
