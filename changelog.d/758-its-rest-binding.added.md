- The REST API follows the HTTP rules of the drafts' chapters "REST
  binding (ITS)". A record answers a strong `ETag`, `"<uid>::<row
  version>"`; a change names it in `If-Match`, compared by RFC 9110's
  strong comparison, and is refused `400` without one and `412` with the
  current tag for a stale one. A lifecycle move is a `POST` of its event,
  answered `201` with the event's `Location` in the execution's history.
  `Prefer: return=minimal`, `identifier` or `representation` chooses the
  body of a creation, `Location` is sent only on `201`, lists take `offset`
  and `fetch`, and a `committer` in `openehr-audit-details` is refused.
  Every refusal carries ITS-REST's error body, `message`, `validationErrors`
  and `errors` coded in the `openehr_proc` or `openehr_cds` terminology,
  and the SMART guard places each path in the scope group of the class it
  addresses.
