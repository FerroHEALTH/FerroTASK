- The store keeps an artefact's approval, its A2b grants and their
  withdrawal, and a Task Planning definition's lifecycle move, each one
  transaction with its signed journal entry that the journal replay applies
  again. An approval covers the OPTs the upload compiled against and
  refuses the uploader; a withdrawn grant no longer acts, and every A2b
  priority set under it reverts with the cause `withdrawal`. A
  definition's decision calls resolve against the stored decision modules.
