- The worklist decides what a caller sees in the store and opens no subject
  key to decide it: tasks by role and ownership, a `patient/` token held to
  its EHR's subject keys through the EHR's blind lookup index, and a task
  whose key an erasure destroyed left out. The CDR is no longer asked per
  EHR which ones the caller's token reads. A page walks a new index in the
  draft's order and stops at its last task, and only the subject keys and
  records of the page's tasks are opened. The answer carries no total unless
  `count=true` asks for one, named in the `openehr-total-count` header, which
  reads every task the caller sees. A worklist call runs 3 statements, down
  from 5.
