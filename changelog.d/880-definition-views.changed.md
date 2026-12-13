- Breaking: a definition's load report and a module's data requirements are
  views of the definition, `GET /definition/{id}?view=load_report` and
  `?view=data_requirement&instant=…&time_zone=…`, and `GET /halt` lists the
  held commit points with the halts. `/definition/{id}/load_report`,
  `/definition/{id}/data_requirement` and `GET /held_commit` are gone.
