- `DELETE /deployment/{version_uid}` withdraws a deployment at its latest
  version under `If-Match`, with the `d` permission of the deployed
  definition's `plan-` or `module-` scope, and answers `204`. The
  withdrawal is the deployment's next version, written with its journal
  entry and kept in its history as `deleted`; the deployment then serves no
  evaluation, CDS Hooks service or re-evaluation, takes no further version,
  and its read answers `204`. A deployment withdrawn already answers `400`,
  a path naming a version that is not the latest `409`. A store made before
  this change is recreated, since the `deployment` table gains a column.
