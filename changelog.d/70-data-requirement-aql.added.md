- The engine compiles each CDS 3.0.0 draft `DATA_REQUIREMENT` at load into one
  AQL query through `openehr-query`, bounded to one EHR and reading the latest
  version of each composition, refuses a requirement the CDS or PROC 2.0.0
  draft forbids with the JSON pointer of the refused member, and runs the
  retrieve's window, currency, selection, uncertain-row, order, reduction and
  cardinality steps on the rows a query returns.
