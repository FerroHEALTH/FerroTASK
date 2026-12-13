- A change of a watched archetype now reads the variable again. Reaching an
  item arms a watch for each requirement of an `on_change` variable its
  waiting conditions read, and each scheduler tick reads the due variables
  again through their populating call under the service identity,
  re-evaluating only the conditions that read them. Before, no watch was
  armed and no re-read was taken.
