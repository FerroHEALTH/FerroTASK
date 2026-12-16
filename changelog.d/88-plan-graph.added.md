- The console draws a work plan as its plan graph, from FerroUI's plan graph
  over the PROC 2.0.0 draft's definition model: each task plan a box, its
  groups, choice branches and discretionary items its tree, each task's
  definition a link, each item's repeat and exit a line, and each sub-plan
  and hand-off an arrow to the plan it names. A work plan's artefact page
  draws the definition alone, and an execution's page draws that execution's
  states over it, the chosen branch marked. `ferrotask-operator-api` gains
  `artefact::Described`, the artefact with its definition as
  `GET /definition/{id}` answers it.
