- At shutdown `serve` stops the journal publisher through its stop channel
  and waits for it within `server.shutdown_timeout`, as it does every other
  lane, so a publication pass in hand finishes.
