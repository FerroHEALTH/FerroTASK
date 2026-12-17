- The perf arm's settle waits for the database to stay under the idle
  limit for at least the longest lane interval of its server, read from
  the server's settings, before the gate's idle phase starts.
