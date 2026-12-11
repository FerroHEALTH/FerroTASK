- The CDR declaration A2b needs is read at
  `{rest_root}/.well-known/smart-configuration` also when the REST root has a
  path, as the reference CDR's `/ferroehr/rest` does; before, the read asked
  a path the CDR does not serve and A2b never enabled.
