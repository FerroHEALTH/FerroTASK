- `POST` and `PUT /deployment` take the governance profile's `DEPLOYMENT` as
  the body and deploy a decision module or a work plan by its `definition`
  through one path: a module's data requirements register as stored queries
  the way a plan's watched requirements do, a member that does not apply to
  the kind of definition is refused with `L-DEPLOYMENT-MEMBER`, and a module
  deployment's parameters, ceiling and new deployment of a deprecated module
  are checked at deploy time. A deployment reads back as `uid`, `version`,
  `content_hash` and the `DEPLOYMENT` with `deployed_by` and `deployed_time`
  (#934).
