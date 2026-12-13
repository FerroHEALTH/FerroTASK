- Breaking: work plan and task definitions and decision modules share one
  tree, `/definition/{definition_id}`. `POST /definition` loads either, its
  kind read from the content's `_type`; `GET /definition` lists both; and
  one set of read, load report, approval, retirement and lifecycle routes
  serves both, each checked in the `plan-` or `module-` family by the
  artefact's kind. One identifier holds one artefact of either kind. A
  module's lifecycle state moves as a definition's does.
