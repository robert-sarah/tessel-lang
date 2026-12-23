//! Named blur / stencil tests (Phase 1 spec): compiles + runs a
//! 4-neighbor blur kernel [H W 3] with boundary clamp and checks the
//! RESULT: known mean value (constant input), clamp reference
//! computed in the test (non-trivial pattern), generated `--test` harness,
//! .

use std::path::PathBuf;
use std::process::Command;

const BLUR_TIR: &str = r#"(module tessel
  (version "0.2")
  (kernel blur
    (params (img (borrow Tensor f32 [H W 3])))
    (where (H Nat) (W Nat))
    (ret (owned Tensor f32 [H W 3]))
    (effects)
    (body
      (out [i j c]
        (/ (+ (+ (+ (img (- i 1) j c) (img (+ i 1) j c)) (img i (- j 1) c)) (img i (+ j 1) c)) (as f32 4)))
    )
  )
  (schedule blur
    (target CPU)
    (tile 4 4)
    (order row_major)
    (vectorize 4)
    (boundary clamp)
  )
)
"#;

/// zero_pad variant: out-of-bounds accesses read 0 instead of clamping.
fn blur_zero_pad_tir() -> String {
    BLUR_TIR.replace("(boundary clamp)", "(boundary zero_pad)")
}

fn clang() -> String {
    if let Ok(p) = std::env::var("LLVM_SYS_191_PREFIX") {
        let c = PathBuf::from(p).join("bin/clang");
        if c.exists() {
            return c.to_string_lossy().to_string();
        }
    }
    "clang".to_string()
}

/// Pilote C : mode 0 = motif img[i][j][c] = ((i*W+j)*3+c)%11 + 1,
/// mode 1 = 7.0 constant; calls tessel_run_blur and prints out.
const BLUR_DRIVER: &str = r#"
#include <stdio.h>
#include <stdlib.h>

extern void tessel_run_blur(float* out, const float* img,
                            long long H, long long W);

int main(int argc, char** argv) {
  long long H = argc > 1 ? atoll(argv[1]) : 8;
  long long W = argc > 2 ? atoll(argv[2]) : 8;
  int mode = argc > 3 ? atoi(argv[3]) : 0;
  long long n = H * W * 3;
  float* img = malloc((size_t)n * sizeof(float));
  float* out = malloc((size_t)n * sizeof(float));
  for (long long i = 0; i < H; i++)
    for (long long j = 0; j < W; j++)
      for (long long c = 0; c < 3; c++) {
        long long idx = (i * W + j) * 3 + c;
        img[idx] = mode == 1 ? 7.0f : (float)(((i * W + j) * 3 + c) % 11) + 1.0f;
      }
  tessel_run_blur(out, img, H, W);
  for (long long i = 0; i < n; i++) printf("%.6f\n", out[i]);
  return 0;
}
"#;

/// parse -> generate_ll -> clang (with C driver) -> run; stdout.
fn build_and_run(tir: &str, args: &[&str], tag: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let module = tessel_ir::parse_module(tir).expect("parse .tir blur");
    let ll = tessel_codegen::generate_ll(&module).expect("generate_ll blur");
    assert!(ll.contains("define i32 @main("), "the harness must define main");
    let ll = ll.replace("define i32 @main(", "define i32 @tessel_harness_main(");
    let dir = std::env::temp_dir().join(format!("tessel_blur_{}_{}", std::process::id(), seq));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let ll_path = dir.join("t.ll");
    let c_path = dir.join("driver.c");
    let bin = dir.join("t.bin");
    std::fs::write(&ll_path, &ll).expect("write .ll");
    std::fs::write(&c_path, BLUR_DRIVER).expect("write driver.c");
    let st = Command::new(clang())
        .args([
            "-O1",
            ll_path.to_str().unwrap(),
            c_path.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
            "-lm",
            "-lpthread",
        ])
        .output()
        .expect("clang lance");
    assert!(
        st.status.success(),
        "{} : clang failed: {}",
        tag,
        String::from_utf8_lossy(&st.stderr)
    );
    let run = Command::new(&bin).args(args).output().expect("binaire execute");
    assert!(
        run.status.success(),
        "{}: binary failed (code {:?}): {}",
        tag,
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).to_string()
}

fn parse_out(out: &str, tag: &str) -> Vec<f64> {
    out.lines()
        .map(|l| {
            l.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("{} : sortie non numerique `{}` : {}", tag, l, e))
        })
        .collect()
}

/// 4-neighbor blur reference, boundary = clamp or zero_pad.
fn blur_ref(img: &[f32], h: usize, w: usize, zero_pad: bool) -> Vec<f64> {
    let mut out = vec![0.0; h * w * 3];
    for i in 0..h {
        for j in 0..w {
            for c in 0..3 {
                let at = |ii: i64, jj: i64| -> f64 {
                    let inb = ii >= 0 && (ii as usize) < h && jj >= 0 && (jj as usize) < w;
                    if !inb {
                        if zero_pad {
                            0.0
                        } else {
                            let ci = (ii.max(0) as usize).min(h - 1);
                            let cj = (jj.max(0) as usize).min(w - 1);
                            img[(ci * w + cj) * 3 + c] as f64
                        }
                    } else {
                        img[(ii as usize * w + jj as usize) * 3 + c] as f64
                    }
                };
                out[(i * w + j) * 3 + c] =
                    (at(i as i64 - 1, j as i64) + at(i as i64 + 1, j as i64)
                        + at(i as i64, j as i64 - 1) + at(i as i64, j as i64 + 1))
                        / 4.0;
            }
        }
    }
    out
}

fn assert_blur(tag: &str, tir: &str, h: usize, w: usize, mode: u32) {
    let out = build_and_run(tir, &[&h.to_string(), &w.to_string(), &mode.to_string()], tag);
    let got = parse_out(&out, tag);
    assert_eq!(got.len(), h * w * 3, "{}: element count", tag);
    let img: Vec<f32> = (0..h * w * 3)
        .map(|idx| {
            if mode == 1 {
                7.0f32
            } else {
                (idx % 11) as f32 + 1.0
            }
        })
        .collect();
    let want = blur_ref(&img, h, w, false);
    for (i, (g, wv)) in got.iter().zip(want.iter()).enumerate() {
        assert!((g - wv).abs() < 1e-4, "{} : out[{}] = {} != {}", tag, i, g, wv);
    }
}

/// Known mean value: blur of a constant 7.0 image = 7.0 everywhere,
/// BORDS COMPRIS (c'est le clamp : sans lui les bords verraient des
/// outside-image contributions would push it below 7).
#[test]
fn blur_8x8x3_valeur_moyenne_connue_clamp() {
    let out = build_and_run(BLUR_TIR, &["8", "8", "1"], "blur constant clamp");
    let got = parse_out(&out, "blur constant clamp");
    assert_eq!(got.len(), 8 * 8 * 3);
    for (i, v) in got.iter().enumerate() {
        assert!((v - 7.0).abs() < 1e-4, "out[{}] = {} != 7.0", i, v);
    }
}

/// Non-trivial pattern: the full result (192 values) is compared against
/// the clamp reference computed in the test, corners and edges included.
#[test]
fn blur_8x8x3_motif_reference_clamp() {
    assert_blur("blur motif clamp", BLUR_TIR, 8, 8, 0);
}

/// Generated harness: tiled variant compared against the naive variant for
/// [8, 8, 3] then [1024, 1024, 3]: "blur [dims] : OK".
#[test]
fn blur_harness_test_mode() {
    let module = tessel_ir::parse_module(BLUR_TIR).expect("parse .tir blur");
    let ll = tessel_codegen::generate_ll(&module).expect("generate_ll blur");
    let dir = std::env::temp_dir().join(format!("tessel_blur_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tmpdir");
    let ll_path = dir.join("t.ll");
    let bin = dir.join("t.bin");
    std::fs::write(&ll_path, &ll).expect("write .ll");
    let st = Command::new(clang())
        .args(["-O1", ll_path.to_str().unwrap(), "-o", bin.to_str().unwrap(), "-lm", "-lpthread"])
        .output()
        .expect("clang lance");
    assert!(
        st.status.success(),
        "clang failed: {}",
        String::from_utf8_lossy(&st.stderr)
    );
    let run = Command::new(&bin).arg("--test").output().expect("binaire execute");
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(
        run.status.success(),
        "harness --test failed: {} {}",
        out,
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(out.contains("blur [8, 8, 3] : OK"), "8x8x3: {}", out);
    assert!(out.contains("blur [1024, 1024, 3] : OK"), "1024x1024x3: {}", out);
    assert!(!out.contains("MISMATCH"), "unexpected MISMATCH: {}", out);
}
