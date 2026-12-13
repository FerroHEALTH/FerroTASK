- The listings of the REST binding page in SQL: approvals, grants, held
  commit points, definitions, the current settings and the open change
  requests read only the rows of their page. A listing without `fetch`
  answers at most 50 rows, as the OpenAPI document states; the executions
  and the population keep their page after the caller's CDR has decided
  which rows the caller reads.
