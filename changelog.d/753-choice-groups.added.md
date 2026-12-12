- Choice groups are chosen at run time: a `condition` or `value` choice
  evaluates its guards over the values in its scope when it is reached and
  when a value it reads changes, a `performer` choice waits as `available`
  for `choose_branch`, and only the chosen branch's body is reached. A
  choice whose guards read patient-derived data is proposed unless the group's
  `confirmation` is `none`, and the store's `confirm_move` and `reject_move`
  apply or reject it. `choose_branch` chooses under the group's scope row
  version, and an override that `override` admits before the chosen body
  has started cancels the body reached for the overridden branch.
