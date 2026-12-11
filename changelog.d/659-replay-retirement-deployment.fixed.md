- The journal replay after a restore applies a retirement and a deployment
  version made in the lost window again, under the original entry, instead
  of stopping at the entry. The `deployment` journal entry now carries the
  version's settings, which the replay writes back.
