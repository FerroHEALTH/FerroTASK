- An event choice group (`CHOICE_GROUP` of `choice_kind` `event`, PROC
  2.0.0 draft) arms each branch's event in that branch's scope when it is
  reached: a timer event as a timer, a notification or item event as the
  item's other events wait. The first event to occur chooses its branch,
  and choosing leaves the other branches' scopes, which disarms their
  events.
