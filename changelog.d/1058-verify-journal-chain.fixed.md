- `ferrotask verify` checks the sink's control-plane journal chain from the
  segment anchor that opens its oldest remaining segment, each entry under
  its role's journal certificate, and reports a segment missing out of
  order, a remaining chain with no covering anchor, an entry that does not
  verify or carries no time of its change, and a sink that lacks an entry
  the store marked published. The job now needs
  `[keys] journal_certificates_file`.
