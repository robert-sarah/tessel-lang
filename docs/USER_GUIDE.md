# Tessel v1.3.0 — User Guide

Compiled language → LLVM → native (x86-64, WASM, AMD/NVIDIA GPU). This guide
covers the v1.3 features: real coroutines, an extended stdlib, a headless
GUI, HTTP/1.1, and a networked package manager.

## Installation

```bash
./install.sh                 # installs tesselc into /usr/local/bin
tesselc build examples/matmul.tes   # → ./build/matmul, native executable
```

See `docs/book/02-installation.md` for building from
source (OCaml 5.3 + dune, stable Rust, LLVM 19).

## async/await coroutines (REAL)

`await f(x)` creates a **ucontext coroutine** (64 KB stack), runs the task
in its own context and resumes the caller at the end — no emulation.
Parameters: any number of i32 scalars; the i32 return value is passed back
to the caller.

```tessel
fn add3(a: i32, b: i32, c: i32) -> i32 ! {Pure} {
    return a + b + c
}

async fn run() ! {IO, Pure} {
    let total = await add3(10, 20, 12)   // 42, via a real coroutine
    println(total.to_string())
    await work(7)                         // side effect, unit return
}

fn main() ! {IO} { run() }
```

v1 limitations (documented): integer scalar parameters only; one awaited
coroutine per caller at a time (spawn_await is blocking);
`Async::spawn`/`Async::sched_run` remain available for lightweight
concurrent workers.

## Stdlib

| Module | Functions |
|---|---|
| `str` | `upper` `lower` `concat` `contains` `starts` `ends` `replace` `split_get` `repeat` `reverse` `len` |
| `math` | `abs` `min` `max` `powi` + `sqrt` `sin` `cos` `floor` `ceil` |
| `fs` | `read` `write` `exists` `size` (regular files and /proc) |
| `time` | `unix_ms` `sleep_ms` |
| `random` | `seed` `next` `range` |
| `app` | `args_count` `arg(i)` `exit` |
| `json` | `get(json, key)` |
| `http` | `get(url)` (HTTP/1.0), `get11(url)` (HTTP/1.1 + keep-alive) |

All of them are real (stdio, libc, LLVM intrinsics) and tested
(48 cargo tests). TLS is not supported — go through a local proxy or wait
for the integration of a TLS library (see PRODUCTION.md).

## GUI: headless canvas

A 32-bit RGBA canvas rendered in **ANSI truecolor** (terminal) and exported
to **HTML/SVG** (one rect per pixel). No X11 window (sandbox with no
display) — for rich applications, generate the SVG and open it in a
browser.

```tessel
use std::canvas
use std::fs

fn main() ! {IO, FS, Alloc, canvas} {
    let cv = canvas::new(320, 200)
    canvas::fill(cv, 0x001020)
    canvas::fill_rect(cv, 10, 10, 100, 40, 0xFF0000)
    canvas::stroke_rect(cv, 5, 5, 310, 190, 0x00FF00)
    canvas::line(cv, 0, 0, 319, 199, 0x0000FF)
    canvas::circle(cv, 260, 100, 40, 0xFFFFFF)
    canvas::fill_circle(cv, 160, 100, 60, 0x8040C0)
    canvas::text(cv, 12, 60, "HELLO TESSEL", 0x00FF00)
    canvas::render_ansi(cv)                          // terminal preview
    canvas::render_html(cv, "out.html")              // SVG export
}
```

Built-in 5×7 font (`0-9 A-Z space - . :`), 6 px per character.

## Package manager tpm

```bash
tesselc tpm init                # project: Tessel.toml, src/main.tes
tesselc tpm serve --port 18900  # local network registry (HTTP)
tesselc tpm add tessel-json@^1.0 --from http://127.0.0.1:18900
tesselc tpm add tessel-math@">=1.0,<2.0" --from http://127.0.0.1:18900
tesselc tpm search json
tesselc tpm build               # compiles src/ + vendor/, sha256 verified
```

Supported semver ranges: `^1.2.3`, `~1.2`, `>=1.0,<2.0`, `1.0.0`, `*`.
Every tarball is sha256-verified before extraction (protected extraction:
absolute paths, `..` and symlinks are rejected).

## Test suites

```bash
make all                 # frontend + backend
cd backend && cargo test # 48 LLVM e2e tests (threads, coroutines, fs,
                         # str, math, json, canvas, http keep-alive, tpm)
./e2e_phase4.sh          # full pipeline (22 cases)
./e2e_phase5.sh          # v1.2/v1.3 (23 cases)
node tests/test_wasm.js  # WASM target
```
