- The runtime settings and the halts on the REST API. `GET /setting` and
  `GET /setting/{group}` read the groups, the settings version in the
  entity tag; `POST /change_request` naming the group, under `If-Match`
  applies an operational or safe change at once and makes any other a
  change request that `GET /change_request` lists, a second person
  decides with `POST /change_request/{id}/decision` and its proposer
  withdraws with `DELETE`. `POST /halt` sets the global halt or an
  artefact's, `DELETE /halt/{id}` releases it with its reason in
  `openehr-audit-details`, `GET /halt` lists what a halt held and `POST
  /held_commit/{commit_id}/decision` releases or discards it,
  and `GET` and `DELETE /halt/safe_mode` read and lift safe mode. Each needs
  its `admin-` scope and the role of its group.
