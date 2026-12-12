- A decision module's `worklist_priority` output has the type
  `Terminology_code`, each value a code reference naming a code of the
  openEHR `task priority` group in a code system reference that lists
  `openehr` among its `openehr_ids` (CDS 3.0.0 draft master03, master09
  `Priority_class`). A module that types one `DV_CODED_TEXT` is refused
  with `L-AUTOMATION`, since EL builds no `DV_CODED_TEXT` a priority could
  come from, and `ferrotask_cds::priority::task_priority` reads the code a
  written value names.
