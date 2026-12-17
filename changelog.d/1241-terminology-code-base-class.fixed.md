- A `Terminology_code` is read and written only as the BASE class
  (`_type` `Terminology_code`, a terminology name in `terminology_id`, the
  optional `terminology_version` and `uri`), as the drafts now define it. A
  `CODE_PHRASE` where a `Terminology_code` is declared is refused in a
  definition, a decision module, an evaluation request and a context value,
  and so is a `uri` that is no RFC 3986 URI or a terminology name with a
  version part. An evaluation writes a code reference with its code
  system's first `openehr_ids` value and version, and a module whose code
  reference names a code system with no `openehr_ids` value is refused with
  `L-TERM-REF`. The console draws a language with every member of the class,
  so a definition whose language carries a version or a `uri` opens.
