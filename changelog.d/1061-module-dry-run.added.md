- `POST /definition?dry_run=true` validates a decision module as it
  validates a work plan or task definition: every load check of the CDS
  3.0.0 draft runs and the answer is the `VALIDATION_REPORT` of each
  failing check's `L-` code, JSON pointer and message, with nothing stored
  or journalled. The CDS draft defines the operation, `validate_module`,
  its report and its REST binding.
