- The change lane reads the CDR as the server starts, then every
  `poll_interval_seconds`, so a commit made while the server was down is
  applied at once. The re-evaluation lane reads each mark's subject key
  inside its drain's transaction.
