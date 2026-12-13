- A group execution seals each record that names a patient under that
  patient's own key. Before, a timer or an act that reached a task focused
  on a patient failed as unsealed. An erasure ends the erased patient's
  members of a group execution as tombstones in the clear, the rest of the
  group runs on, and `read_history` returns the patient's events as
  `erased` placeholders while the chain still verifies.
