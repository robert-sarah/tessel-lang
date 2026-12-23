# Tutorial 13 — Async: what actually exists

The async runtime = threads + join (no cooperative scheduler in 1.0). Write `fn fetch(url: String) -> i32 ! {Pure}`, spawn, join. Replay the diagnostics: bad_async.tes (E-ASYNC-001), bad_send.tes (E-ASYNC-002). http is emulated (200 without any network).
