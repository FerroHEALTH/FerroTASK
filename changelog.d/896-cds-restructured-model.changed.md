- Decision modules are read on the restructured CDS 3.0.0 draft model of
  `openehr-cds` 0.17.0: the lifecycle state is the description's
  `lifecycle_state`, one of the five states, and a `published` module
  carries an approval of its own digest beside its signature; the intended
  use sits on the module, module pins are artefact pins of kind `module`,
  an output's target is `target_template_id` and `target_path`, and the
  values of inputs, parameters and outputs are canonical JSON. A module's
  tests are its `test_cases`, each naming the outputs an authorisation
  covers in `authorised_outputs`.
