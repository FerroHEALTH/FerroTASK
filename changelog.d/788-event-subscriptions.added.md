- Event subscriptions on the REST API (PROC 2.0.0 draft, `subscribe`).
  `POST /subscription` takes a `SUBSCRIPTION` with its filter and `https`
  endpoint, `GET /subscription/{uid}` reads it, and `DELETE` ends it
  under `If-Match` and keeps it. A subscription needs
  `admin-subscription` and the subscriber's `execution-` read scope for
  every definition its filter can match. Each matching event recorded
  after the subscription is made reaches the endpoint as one
  `EVENT_DELIVERY` per execution, in sequence order, retried until a
  `2xx` answer. The new `[credentials.outbound] trust_roots_file` names
  the roots the endpoint's certificate is verified against; without it
  no subscription is taken.
