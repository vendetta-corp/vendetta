# Plugin UI: providers

One model, the next step:

A `set_providers` provider becomes a `connections` contribution with a `provider`
element (its `name`, `description`, `icon`, `origin`, `state`, `flow`, `actions`, `items`,
`confirm_off`, drawn as today); `offers.project_source` a `new_project` contribution
calling `list`; `items` with share switches a `people` slot with `toggle_row`;
`provider_call`/`take`/`reply` become `ui_call`/`take`/`reply`; the 2 s `providers`
reread becomes the `ui` event. `offers.git_host` stays a worker declaration.

This step shares the call registry; the next moves GitHub, the worker's admin-given
providers, and the Claude proxy's share items onto these slots and drops
`set_providers`' UI fields.

