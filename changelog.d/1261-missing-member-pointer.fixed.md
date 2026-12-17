- A decision module that leaves out a mandatory member is refused with
  `L-JSON-SHAPE` at the member's own JSON pointer, such as
  `/lifecycle/experimental`, not at the object that lacks it.
