//! Tests e2e tensor : tessel_tensor_zeros / ones / from_slice.
//!
//! Same style as stdlib_e2e.rs: inline .tir -> parse -> generate_ll ->
//! clang -> run -> assertions on the program's real output.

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
        "tessel_tensor_e2e_{}_{}",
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

#[test]
fn tensor_zeros_len_zero_rempli() {
    let out = build_and_run(&tir_main(
        r#"(let z (call tensor::zeros 4))
      (let n (method z.len))
      (expr (call println (method n.to_string)))
      (for x z (expr (call println (method x.to_string))))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "4", "len zeros");
    // elements = 0.0 -> "0.0" (%.2f format, trim keeps 1 decimal)
    for (i, l) in lines.iter().skip(1).enumerate() {
        assert_eq!(*l, "0.0", "element {} of zeros", i);
    }
    assert_eq!(lines.len(), 5, "1 len + 4 elements");
}

#[test]
fn tensor_ones_un_rempli() {
    let out = build_and_run(&tir_main(
        r#"(let o (call tensor::ones 3))
      (let n (method o.len))
      (expr (call println (method n.to_string)))
      (for x o (expr (call println (method x.to_string))))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "3", "len ones");
    for (i, l) in lines.iter().skip(1).enumerate() {
        assert_eq!(*l, "1.0", "element {} of ones", i);
    }
    assert_eq!(lines.len(), 4, "1 len + 3 elements");
}

#[test]
fn tensor_from_slice_parse_valeurs() {
    let out = build_and_run(&tir_main(
        r#"(let s (call tensor::from_slice "1.5,2.5,3.5"))
      (let n (method s.len))
      (expr (call println (method n.to_string)))
      (for x s (expr (call println (method x.to_string))))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "3", "len from_slice");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "1.5", "s[0]");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "2.5", "s[1]");
    assert_eq!(lines.get(3).copied().unwrap_or(""), "3.5", "s[2]");
}

#[test]
fn tensor_from_slice_espaces_et_virgule_finale() {
    // spaces around values + trailing comma ignored
    let out = build_and_run(&tir_main(
        r#"(let s (call tensor::from_slice " 1 , 2.25 ,"))
      (let n (method s.len))
      (expr (call println (method n.to_string)))
      (for x s (expr (call println (method x.to_string))))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "2", "len avec espaces");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "1.0", "s[0]");
    assert_eq!(lines.get(2).copied().unwrap_or(""), "2.25", "s[1]");
}

#[test]
fn tensor_iter_noop_puis_for_in() {
    // .iter() method: identity no-op, the for-in then iterates the Vec
    let out = build_and_run(&tir_main(
        r#"(let s (call tensor::from_slice "7,9"))
      (for x (method s.iter) (expr (call println (method x.to_string))))"#,
    ));
    let lines: Vec<&str> = out.0.lines().collect();
    assert_eq!(lines.first().copied().unwrap_or(""), "7.0", "iter s[0]");
    assert_eq!(lines.get(1).copied().unwrap_or(""), "9.0", "iter s[1]");
}
