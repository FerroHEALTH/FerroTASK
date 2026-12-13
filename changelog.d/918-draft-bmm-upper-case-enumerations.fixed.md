- The CDS 3.0.0 draft schema's `RM_ENTRY_CLASS` enumeration lists the five
  entry classes its table gives, `OBSERVATION`, `EVALUATION`, `INSTRUCTION`,
  `ACTION` and `ADMIN_ENTRY`; it was empty. The draft schema generator now
  reads a class-name item and refuses an enumeration row it cannot read or
  a table that lists no item.
