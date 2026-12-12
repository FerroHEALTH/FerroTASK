- A context variable declared `Real` reads its stored value: the number's
  decimal text is rounded once to a 32-bit float, and a number outside that
  range is refused. A condition that reads such a variable, a repeat's
  `until_condition` among them, now evaluates.
