- The Task Planning loader reads the restructured PROC 2.0.0 draft model.
  It derives which variables are patient-derived, refuses `null` and `[]`
  in a definition, and holds rule D9: a `published` definition loads only
  with the digest of its canonical form, a signature and an approval, and a
  definition in `rejected` does not load. A definition is stored as its
  canonical form with its `authentication` beside it, and
  `create_execution` refuses a published definition with no approval of its
  digest with `P-NOT-APPROVED`. The RFC 8785 canonical form and its digests
  move from `ferrotask-cds` to `ferrotask_tp::canonical`, which both
  artefact kinds read.
