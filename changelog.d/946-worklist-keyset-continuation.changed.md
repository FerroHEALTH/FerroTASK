- The worklist pages by an opaque continuation in place of `offset`: each
  page names in the `openehr-continuation` header the place after the last
  task it considered, and the next request passes it as `continuation`. A
  page walks the order index from that place, so page 10 costs what page 1
  does, and a task that leaves or joins the list before the place no longer
  shifts the next page. A worklist request with `offset` is refused.
