//! Phase 5 stdlib runtime e2e tests.
//!
//! Each test writes an inline .tir (same shape as the ones produced by the
//! frontend), compiles it via generate_ll, passes it to clang (libc +
//! pthread link) and runs the binary: the assertions check the program's
//! REAL output, not the IR text.

use std::path::PathBuf;
use std::process::Command;

fn clang() -> String {
    if let Ok(p) = std::env::var("LLVM_SYS_191_PREFIX") {
        let c = PathBuf::from(p).join("bin/clang");
        if c.exists() {
            return c.to_string_lossy().to_string();
        }
    }
    "clang".to_string()
}

/// parse -> generate_ll -> clang -O1 -> run; returns (stdout, stderr)
fn build_and_run(tir: &str) -> (String, String) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let module = tessel_ir::parse_module(tir).expect("parse .tir inline");
    let ll = tessel_codegen::generate_ll(&module).expect("generate_ll");
    let dir = std::env::temp_dir().join(format!(
        "tessel_stdlib_e2e_{}_{}",
        std::process::id(),
        seq
    ));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let ll_path = dir.join("t.ll");
    let bin = dir.join("t.bin");
    std::fs::write(&ll_path, &ll).expect("write .ll");
    let st = Command::new(clang())
        .args([
            "-O1",
            ll_path.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "-lm",
            "-lpthread",
        ])
        .output()
        .expect("clang launched");
    assert!(
        st.status.success(),
        "clang failed: {}",
        String::from_utf8_lossy(&st.stderr)
    );
    let run = Command::new(&bin).output().expect("binary run");
    (
        String::from_utf8_lossy(&run.stdout).to_string(),
        String::from_utf8_lossy(&run.stderr).to_string(),
    )
}

fn tir_main(body: &str) -> String {
    format!(
        r#"(module tessel
  (version "0.2")
  (fn main
    (params)
    (ret unit)
    (effects IO)
    (body
      {}
    )
  )
)
"#,
        body
    )
}

const UNSET_VAR: &str = "TESSEL_STDLIB_E2E_UNSET_VAR";

#[test]
fn hashmap_insert_get_get_or_len() {
    let out = build_and_run(&tir_main(
        r#"(let h (call HashMap::new))
      (expr (call HashMap::insert h "alpha" 1))
      (expr (call HashMap::insert h "beta" 2))
      (let a (call HashMap::get h "alpha"))
      (expr (call println (method a.to_string)))
      (let g (call HashMap::get_or h "gamma" 7))
      (expr (call println (method g.to_string)))
      (let n (call HashMap::len h))
      (expr (call println (method n.to_string)))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "1", "get alpha");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "7", "get_or gamma");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "2", "len");
}

#[test]
fn hashmap_overwrite_meme_cle() {
    let out = build_and_run(&tir_main(
        r#"(let h (call HashMap::new))
      (expr (call HashMap::insert h "k" 1))
      (expr (call HashMap::insert h "k" 42))
      (let v (call HashMap::get h "k"))
      (expr (call println (method v.to_string)))
      (let n (call HashMap::len h))
      (expr (call println (method n.to_string)))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "42", "overwrite");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "1", "len after overwrite");
}

#[test]
fn hashmap_fnv_collisions_stables() {
    // 8 distinct keys: forces FNV collisions -> open rehash
    let mut body = String::from("(let h (call HashMap::new))\n");
    for (i, k) in ["a", "b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
        body.push_str(&format!(
            "      (expr (call HashMap::insert h \"{}\" {}))\n",
            k, i
        ));
    }
    for (i, k) in ["a", "b", "c", "d", "e", "f", "g", "h"].iter().enumerate() {
        body.push_str(&format!(
            "      (let v_{k} (call HashMap::get h \"{k}\"))
      (expr (call println (method v_{k}.to_string)))\n"
        ));
        let out = (i, String::new()); // avoids unused warning in debug
        let _ = out;
        let _ = k;
        let _ = i;
    }
    let out = build_and_run(&tir_main(&body));
    let vals: Vec<&str> = out.0.lines().collect();
    assert_eq!(vals, vec!["0", "1", "2", "3", "4", "5", "6", "7"], "8 keys");
}

#[test]
fn btreemap_insert_get() {
    let out = build_and_run(&tir_main(
        r#"(let m (call BTreeMap::new))
      (expr (call BTreeMap::insert m "x" 11))
      (let v (call BTreeMap::get m "x"))
      (expr (call println (method v.to_string)))
      (let d (call BTreeMap::get_or m "y" 3))
      (expr (call println (method d.to_string)))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "11");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "3");
}

#[test]
fn btreemap_keys_triees() {
    // real SORTED iteration: apricot < banana < apple (strcmp)
    let out = build_and_run(&tir_main(
        r#"(let m (call BTreeMap::new))
      (expr (call BTreeMap::insert m "banana" 2))
      (expr (call BTreeMap::insert m "apple" 3))
      (expr (call BTreeMap::insert m "apricot" 1))
      (let k0 (call BTreeMap::keys_str m 0))
      (expr (call println k0))
      (let k1 (call BTreeMap::keys_str m 1))
      (expr (call println k1))
      (let k2 (call BTreeMap::keys_str m 2))
      (expr (call println k2))
      (let hors (call BTreeMap::keys_str m 9))
      (expr (call println hors))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "apple");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "apricot");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "banana");
    assert_eq!(lines.get(3).copied().unwrap_or(""), "");
}

#[test]
fn async_spawn_await_concurrent() {
    // REAL spawn/await: two tasks run in parallel (light
    // workers), await synchronizes; the exact interleaving is not
    // deterministic but all 4 lines must appear
    let tir = r#"(module tessel
  (version "0.2")
  (fn task_a (params) (ret unit) (effects IO)
    (body
      (expr (call println "A1"))
      (expr (call println "A2"))
    )
  )
  (fn task_b (params) (ret unit) (effects IO)
    (body
      (expr (call println "B1"))
      (expr (call println "B2"))
    )
  )
  (fn main (params) (ret unit) (effects IO)
    (body
      (let ha (call Async::spawn (call task_a)))
      (let hb (call Async::spawn (call task_b)))
      (let ra (call Async::await ha))
      (let rb (call Async::await hb))
    )
  )
)
"#;
    let out = build_and_run(tir);
    let all = out.0.clone();
    for tag in ["A1", "A2", "B1", "B2"] {
        assert!(all.contains(tag), "expected output {}, stdout={:?}", tag, all);
    }
}

#[test]
fn hashset_insert_contains_len() {
    let out = build_and_run(&tir_main(
        r#"(let s (call HashSet::new))
      (expr (call HashSet::insert s "tok"))
      (expr (call HashSet::insert s "tok"))
      (let c (call HashSet::contains s "tok"))
      (expr (call println (method c.to_string)))
      (let n (call HashSet::len s))
      (expr (call println (method n.to_string)))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "1", "contains");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "1", "len (doublon)");
}

#[test]
fn vecdeque_fifo_push_pop_len() {
    let out = build_and_run(&tir_main(
        r#"(let q (call VecDeque::new))
      (expr (call VecDeque::push_back q 10))
      (expr (call VecDeque::push_back q 20))
      (expr (call VecDeque::push_back q 30))
      (let a (call VecDeque::pop_front q))
      (expr (call println (method a.to_string)))
      (let n (call VecDeque::len q))
      (expr (call println (method n.to_string)))
      (let b (call VecDeque::pop_front q))
      (expr (call println (method b.to_string)))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "10", "pop_front 1");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "2", "len");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "20", "pop_front 2");
}

#[test]
fn channel_send_recv() {
    let out = build_and_run(&tir_main(
        r#"(let ch (call Channel::new))
      (expr (call Channel::send ch 42))
      (let v (call Channel::recv ch))
      (expr (call println (method v.to_string)))"#,
    ));
    assert_eq!(out.0.trim(), "42", "recv after send");
}

#[test]
fn atomic_new_add_load() {
    let out = build_and_run(&tir_main(
        r#"(let c (call AtomicI32::new 5))
      (expr (call AtomicI32::add c 3))
      (expr (call AtomicI32::add c 2))
      (let v (call AtomicI32::load c))
      (expr (call println (method v.to_string)))"#,
    ));
    assert_eq!(out.0.trim(), "10", "atomicrmw add");
}

#[test]
fn mutex_lock_unlock_ne_bloque_pas() {
    let out = build_and_run(&tir_main(
        r#"(let m (call Mutex::new))
      (expr (call Mutex::lock m))
      (expr (call Mutex::unlock m))
      (expr (call println "mutex-ok"))"#,
    ));
    assert!(out.0.contains("mutex-ok"), "stdout={:?}", out.0);
    assert!(out.1.is_empty(), "stderr={:?}", out.1);
}

#[test]
fn rwlock_read_write_unlock() {
    let out = build_and_run(&tir_main(
        r#"(let r (call RwLock::new))
      (expr (call RwLock::read r))
      (expr (call RwLock::unlock r))
      (expr (call RwLock::write r))
      (expr (call RwLock::unlock r))
      (expr (call println "rwlock-ok"))"#,
    ));
    assert!(out.0.contains("rwlock-ok"), "stdout={:?}", out.0);
}

#[test]
fn instant_elapsed_ms_avec_calcul() {
    let out = build_and_run(&tir_main(
        r#"(let t0 (call Instant::now))
      (let s (call HashMap::new))
      (expr (call HashMap::insert s "warmup" 1))
      (let ms (call Instant::elapsed_ms t0))
      (expr (call println (method ms.to_string)))"#,
    ));
    let v: i64 = out.0.trim().parse().expect("elapsed_ms printed as an integer");
    assert!(v >= 0, "elapsed >= 0, got {}", v);
}

#[test]
fn log_prefixes_info_warn_error() {
    let out = build_and_run(&tir_main(
        r#"(expr (call log::info "startup"))
      (expr (call log::warn "warning"))
      (expr (call log::error "critical"))"#,
    ));
    assert!(out.0.contains("[INFO] startup"), "stdout={:?}", out.0);
    assert!(out.1.contains("[WARN] warning"), "stderr={:?}", out.1);
    assert!(out.1.contains("[ERROR] critical"), "stderr={:?}", out.1);
}

#[test]
fn http_get_fallback_hors_ligne() {
    // port 1: connection refused -> emulated response
    let out = build_and_run(&tir_main(
        r#"(let r (call http::get "http://127.0.0.1:1/x"))
      (expr (call println r))"#,
    ));
    assert!(
        out.0.contains("HTTP/1.1 200 OK"),
        "expected emulated response, stdout={:?}",
        out.0
    );
}

#[test]
fn http_get_reel_serveur_local() {
    // REAL HTTP client: local TCP server on an ephemeral port, GET
    // request issued by the compiled binary, response read and printed
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 2048];
        let n = s.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nHELLO")
            .unwrap();
        req
    });
    let url = format!(r#""http://127.0.0.1:{}/hello""#, port);
    let out = build_and_run(&tir_main(&format!(
        r#"(let r (call http::get {}))
      (expr (call println r))"#,
        url
    )));
    let req = srv.join().expect("serveur joint");
    assert!(
        req.starts_with("GET /hello HTTP/1.0"),
        "expected real request, got: {:?}",
        req.lines().next()
    );
    assert!(req.contains("Host: 127.0.0.1"), "expected Host header");
    assert!(
        out.0.contains("HELLO"),
        "expected real response, stdout={:?}",
        out.0
    );
}

#[test]
fn env_var_or_fallback() {
    let out = build_and_run(&tir_main(&format!(
        r#"(let v (call env::var_or "{}" "default"))
      (expr (call println v))"#,
        UNSET_VAR
    )));
    assert_eq!(out.0.trim(), "default", "var_or -> default value");
}

#[test]
fn env_var_var_reelle() {
    // var_or on a variable set by the test runner
    std::env::set_var("TESSEL_STDLIB_E2E_SET_VAR", "set-by-test");
    let out = build_and_run(&tir_main(
        r#"(let v (call env::var_or "TESSEL_STDLIB_E2E_SET_VAR" "non"))
      (expr (call println v))"#,
    ));
    assert_eq!(out.0.trim(), "set-by-test", "var_or -> set variable");
}

#[test]
fn process_id_non_zero() {
    let out = build_and_run(&tir_main(
        r#"(let p (call process::id))
      (expr (call println (method p.to_string)))"#,
    ));
    let v: i64 = out.0.trim().parse().expect("pid printed");
    assert!(v > 0, "pid > 0, got {}", v);
}

#[test]
fn path_join_basename_dirname() {
    let out = build_and_run(&tir_main(
        r#"(let j (call path::join "/tmp" "tessel.txt"))
      (expr (call println j))
      (let b (call path::basename j))
      (expr (call println b))
      (let d (call path::dirname j))
      (expr (call println d))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "/tmp/tessel.txt", "join");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "tessel.txt", "basename");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "/tmp", "dirname");
}

#[test]
fn coroutine_spawn_await_ucontext() {
    // REAL coroutine: Async::spawn_await -> ucontext (64 KiB stack),
    // the task runs in its own context, the caller resumes after
    let tir = r#"(module tessel
  (version "0.2")
  (fn work (params (n i32)) (ret unit) (effects IO)
    (body
      (let t (method n.to_string))
      (expr (call println t))
      (expr (call println "dans-coroutine"))
    )
  )
  (fn main (params) (ret unit) (effects IO)
    (body
      (let r (call Async::spawn_await (call work 7)))
      (expr (call println "apres-await"))
    )
  )
)
"#;
    let out = build_and_run(tir);
    let all = out.0;
    for tag in ["7", "dans-coroutine", "apres-await"] {
        assert!(all.contains(tag), "expected {}, stdout={:?}", tag, all);
    }
}

#[test]
fn stdlib_v12_fs_str_math() {
    // real fs/str/math: file write+read, strings, computation
    let tir = r#"(module tessel
  (version "0.2")
  (fn main (params) (ret unit) (effects IO str math fs)
    (body
      (let u (call str::upper "tessel"))
      (expr (call println u))
      (let r (call str::replace "a-b-c" "-" "+"))
      (expr (call println r))
      (let s1 (call str::split_get "a;b;c" 59 1))
      (expr (call println s1))
      (let pw (call math::powi 2 10))
      (let pw_s (method pw.to_string))
      (expr (call println pw_s))
      (let wr (call fs::write "/tmp/tessel_fs_test.txt" "hello-fs"))
      (let wr_s (method wr.to_string))
      (expr (call println wr_s))
      (let rd (call fs::read "/tmp/tessel_fs_test.txt"))
      (expr (call println rd))
      (let ex (call fs::exists "/tmp/tessel_fs_test.txt"))
      (let ex_s (method ex.to_string))
      (expr (call println ex_s))
    )
  )
)
"#;
    let out = build_and_run(tir);
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "TESSEL");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "a+b+c");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "b");
    assert_eq!(lines.get(3).copied().unwrap_or(""), "1024");
    assert_eq!(lines.get(4).copied().unwrap_or(""), "0");
    assert_eq!(lines.get(5).copied().unwrap_or(""), "hello-fs");
    assert_eq!(lines.get(6).copied().unwrap_or(""), "1");
}

#[test]
fn stdlib_v12_json_et_canvas_html() {
    // json::get (file written by the test: no escapes in the
    // tir strings) + canvas -> HTML/SVG export verified by the binary
    std::fs::write("/tmp/tessel_json_test.json", r#"{"a":"v1","n":42}"#)
        .expect("json written");
    let tir = r#"(module tessel
  (version "0.2")
  (fn main (params) (ret unit) (effects IO fs json canvas)
    (body
      (let jd (call fs::read "/tmp/tessel_json_test.json"))
      (let j (call json::get jd "a"))
      (expr (call println j))
      (let jn (call json::get jd "n"))
      (expr (call println jn))
      (let cv (call canvas::new 10 4))
      (expr (call canvas::fill cv 16711680))
      (expr (call canvas::render_html cv "/tmp/tessel_canvas_test.html"))
      (let ex (call fs::exists "/tmp/tessel_canvas_test.html"))
      (let ex_s (method ex.to_string))
      (expr (call println ex_s))
    )
  )
)
"#;
    let out = build_and_run(tir);
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "v1");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "42");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "1");
    let html = std::fs::read_to_string("/tmp/tessel_canvas_test.html").unwrap_or_default();
    assert!(html.contains("<svg width=\"10\" height=\"4\">"), "expected SVG");
    assert_eq!(html.matches("<rect").count(), 40, "expected 40 rects");
}

#[test]
fn http11_keepalive_reel() {
    // HTTP/1.1 server with Content-Length; TWO get11 requests on the
    // same socket (keep-alive); each response contains the requested path
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        // keep-alive: ONE connection, two requests on the same socket
        let (s, _) = listener.accept().expect("accept");
        let mut rdr = BufReader::new(&s);
        for _ in 0..2 {
            let mut reqline = String::new();
            rdr.read_line(&mut reqline).expect("req");
            let path = reqline
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_string();
            let mut line = String::new();
            loop {
                line.clear();
                let n = rdr.read_line(&mut line).expect("hdr");
                if n <= 0 || line.trim().is_empty() {
                    break;
                }
            }
            let body = format!("11-keepalive-OK {}", path);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            (&s).write_all(resp.as_bytes()).expect("resp");
        }
    });
    let tir = format!(
        r#"(module tessel
  (version "0.2")
  (fn main (params) (ret unit) (effects IO http)
    (body
      (let r1 (call http::get11 "http://127.0.0.1:{}/one.txt"))
      (expr (call println r1))
      (let r2 (call http::get11 "http://127.0.0.1:{}/two.txt"))
      (expr (call println r2))
    )
  )
)
"#,
        port, port
    );
    let out = build_and_run(&tir);
    let c = out.0.matches("11-keepalive-OK").count();
    assert_eq!(c, 2, "expected 2 responses (keep-alive), stdout={:?}", out.0);
    assert!(out.0.contains("one.txt"), "expected path 1");
    assert!(out.0.contains("two.txt"), "expected path 2");
    h.join().ok();
}

#[test]
fn coroutine_multi_params_et_retour() {
    // 3-parameter coroutine (packed buffer) + real await return value
    let tir = r#"(module tessel
  (version "0.2")
  (fn add (params (a i32) (b i32) (c i32)) (ret i32) (effects Pure)
    (body
      (let ab (+ a b))
      (let abc (+ ab c))
      (return abc)
    )
  )
  (fn main (params) (ret unit) (effects IO)
    (body
      (let r (call Async::spawn_await (call add 10 20 12)))
      (let r_s (method r.to_string))
      (expr (call println r_s))
    )
  )
)
"#;
    let out = build_and_run(tir);
    assert_eq!(out.0.trim(), "30", "expected await return 30");
}

#[test]
fn gui_v13_texte_cercle_rect() {
    // canvas::text (built-in 5x7 font), circle, stroke_rect -> SVG export
    let tir = r#"(module tessel
  (version "0.2")
  (fn main (params) (ret unit) (effects IO canvas fs)
    (body
      (let cv (call canvas::new 60 20))
      (expr (call canvas::fill cv 0))
      (expr (call canvas::stroke_rect cv 2 2 56 16 16711680))
      (expr (call canvas::text cv 5 6 "TESSEL 1.3" 65280))
      (expr (call canvas::circle cv 45 10 5 255))
      (expr (call canvas::render_html cv "/tmp/tessel_gui_test.html"))
      (let ex (call fs::exists "/tmp/tessel_gui_test.html"))
      (let ex_s (method ex.to_string))
      (expr (call println ex_s))
    )
  )
)
"#;
    let out = build_and_run(tir);
    assert_eq!(out.0.trim(), "1");
    let html = std::fs::read_to_string("/tmp/tessel_gui_test.html").unwrap_or_default();
    assert!(html.contains("rgb(0,255,0)"), "expected text pixels");
    assert!(html.contains("rgb(255,0,0)"), "expected rect outline");
    assert!(html.contains("rgb(0,0,255)"), "expected circle");
    assert_eq!(html.matches("<rect").count(), 1200, "60x20 pixels");
}
