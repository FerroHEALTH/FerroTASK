- The access record lane: every access to patient data through FerroTASK,
  attended or unattended, writes one Regulation (EU) 2025/327 Annex II 3.2
  access record through `ehds-logging`, sent as an IHE BALP `AuditEvent` to
  the deployment's audit record repository over the ITI-20 ATX: FHIR Feed
  through `ihe-atna`. The new `[audit]` bootstrap section names the
  repository, the spool and the category map. Each CDR call that reaches
  patient data, each halt, release and lift of safe mode, and each erasure
  run and decision is recorded; an access whose record has no place in the
  spool is refused before it reaches the CDR, and a CDR identity is
  refused without `[audit]`.
