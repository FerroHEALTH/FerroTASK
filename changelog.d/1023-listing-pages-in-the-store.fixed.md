- `GET /work_plan_execution` reads a page from the store a slice at a
  time over an index on the listing order, with each execution's record
  in the same statement, and stops once the page is full. It used to read
  every execution and open each record in a statement of its own before it
  paged. The offset, the order and the refusals are unchanged (#1023).
