- Breaking: every change to a settings group or a user mapping is proposed
  at `POST /change_request` with `{"group": …, "value": …}`. The user
  mappings are the settings group `user_mapping`, read at `GET
  /setting/user_mapping`; `/setting/{group}/change_request`, `/user_mapping`
  and `/user_mapping/change_request` are gone.
