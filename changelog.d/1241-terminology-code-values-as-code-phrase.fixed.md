- A `Terminology_code` in an evaluation's input, parameter and output
  values, a module's test cases and a work plan's context values is written
  and read only as a `CODE_PHRASE` with a `TERMINOLOGY_ID`, the form the CDS
  draft's "Foundation types" fixes. A value with `_type` `Terminology_code`
  is refused (`R-INPUT` or `R-PARAMETER` for a request), and a code from a
  system with no openEHR id is written with the system's canonical URI as
  its terminology id, with no `uri` member.
