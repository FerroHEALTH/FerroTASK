- Ending, suspending, resuming and correcting an execution, and re-deriving
  its timers at start, read the execution through the same unit of work as a
  transition, and the execution's state reads before activation, when it has
  no timeline yet. A transition runs one statement fewer.
