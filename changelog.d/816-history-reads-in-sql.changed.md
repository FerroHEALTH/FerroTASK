- A write route finds the event its operation recorded among the history rows
  after the operation's start, read by sequence and event kind in SQL, and
  `read_history`, a history segment and one event read only the rows they
  answer with, paged in SQL, so none of them reads and unseals the whole
  history of a long-running execution.
