- The quickstart `compose.yaml` makes its secret files readable by the
  containers' own users under Docker, inside a `0700` directory that keeps
  them private on the host, and its PostgreSQL init script refuses a missing,
  unreadable or empty password file where it created a role with no password.
