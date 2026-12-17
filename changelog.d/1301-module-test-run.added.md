- The REST API runs a decision module's test cases: `POST /test_report` for
  a module that is not loaded and `GET /definition/{module_id}/test_report`
  for a loaded one, the CDS draft's `run_tests`. Each answers the
  `TEST_REPORT` of every case with its differences in the order the case
  runs and its `EVALUATION_RESULT` as the trace, reads no EHR and stores
  nothing. A terminology question no fixture of a case answers now fails
  the case, as the draft's "How a case runs" requires.
