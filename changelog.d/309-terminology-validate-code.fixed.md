- A `$validate-code` answer of `result` `false` that carries an error issue,
  such as an unknown value set or code system, now fails the `is_a`
  evaluation with a typed error instead of reading as "not a member". The
  `terminology` setting refuses a code URI prefix that is empty, not an
  absolute URI, covers its system URI, is a value set form or overlaps
  another system's prefix.
