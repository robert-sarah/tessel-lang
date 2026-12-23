# Programming Tessel — Chapter 13: Stdlib: net, path, time, log

Four infrastructure modules (Phase 3):

- **std::net**: TcpListener, TcpStream, UdpSocket and `std::net::http` — note: **http is emulated** (no real socket in the sandbox; `examples/async.tes` returns 200 without any network). The TCP/UDP types are parsed and typed;
- **std::path**: Path, PathBuf for file paths;
- **std::time**: `now`, Duration, Instant (timing);
- **std::log**: structured logging, interoperable with the custom `Log` effect from chapter 8.

```tessel
effect Log { fn log(msg: String) -> () }
// std::log prints; the Log effect lets the caller decide on the backend
```

The Tessel rule: anything that touches the outside world is a declared **effect** (`! {IO, FS, Net, ...}`), never implicit. A fn without an effects clause is pure — the compiler rejects it if it calls println (E-EFFECT-001). This is what allows the REPL to offer `:effects expr` and the LSP to display effects on hover.
