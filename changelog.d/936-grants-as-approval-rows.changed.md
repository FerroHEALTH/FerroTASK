- Breaking: an A2b grant names the `score` outputs it covers (the
  governance profile's `AUTOMATION_GRANT.outputs`), and the score check
  acts only under a grant that names the output it commits. Grants and
  their withdrawals are rows of `/definition/{id}/approval`: a `POST` with
  `_type` `AUTOMATION_GRANT` or `GRANT_WITHDRAWAL`, each read at
  `.../approval/grant-{n}`; an approval's body names `_type` `APPROVAL`.
  `/definition/{id}/automation_grant` and its rows are gone.
