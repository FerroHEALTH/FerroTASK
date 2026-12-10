- A timer that fires while another transaction leaves the scope it is armed
  in no longer deadlocks with that leave: the leave locks the scope row so
  that the timer's foreign key check passes, and waits for the firing to
  commit.
