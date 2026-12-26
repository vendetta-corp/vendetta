# Apps: transport tests

Where app transport tests go ([Apps](apps.md)). Each pairs with the real plugin on owned state.

- `plugins/app/src/app_server/tests/` runs the whole plugin in process against a stand-in worker (`plugin.rs`); put new transport tests there. `tests/app_transport.py` (nightly) keeps only the worker-side parts.
