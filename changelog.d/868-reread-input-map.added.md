- The re-read lane and the worklist's re-check read a watched variable
  whose `QUERY_CALL` maps inputs. The engine evaluates the call's
  `input_map` over the values the variable's scope reads, through the same
  evaluation a system call's arguments take, and binds each value as the
  query's parameter. Before this, such a variable was refused and its
  re-reads stayed pending (#868).
