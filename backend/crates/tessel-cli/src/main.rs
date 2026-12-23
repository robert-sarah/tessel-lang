//! tesselc-backend: file.tir -o file.ll
//! Parses the .tir, applies the schedule, generates the LLVM IR (inkwell).
//! GPU mode Phase 3: `tesselc-backend gpu file.tir --target=vulkan -o out.spv`

use std::process::exit;

fn usage() {
    eprintln!(
        "usage: tesselc-backend <file.tir> [-o <file>] [--wasm <export>]\n       tesselc-backend gpu <file.tir> [--target=vulkan|cuda|metal] [-o <file>]"
    );
}

/// GPU mode: parses the .tir, finds the GPU schedule and emits the target
/// artifact (.spv / .ptx / .metal).
fn run_gpu(args: &[String]) {
    let mut input = String::new();
    let mut output = String::new();
    let mut target: Option<tessel_codegen::gpu::Target> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if let Some(t) = a.strip_prefix("--target=") {
            match tessel_codegen::gpu::Target::from_name(t) {
                Some(t) => target = Some(t),
                None => {
                    eprintln!("error: unknown GPU target `{}` (vulkan|cuda|metal)", t);
                    exit(2);
                }
            }
        } else if a == "--target" {
            i += 1;
            let t = args.get(i).map(|s| s.as_str()).unwrap_or("");
            match tessel_codegen::gpu::Target::from_name(t) {
                Some(t) => target = Some(t),
                None => {
                    eprintln!("error: unknown GPU target `{}` (vulkan|cuda|metal)", t);
                    exit(2);
                }
            }
        } else if a == "-o" {
            i += 1;
            output = args.get(i).cloned().unwrap_or_default();
        } else if a.starts_with('-') {
            eprintln!("unknown gpu argument: {}", a);
            usage();
            exit(2);
        } else if input.is_empty() {
            input = a.to_string();
        } else {
            eprintln!("unexpected argument: {}", a);
            usage();
            exit(2);
        }
        i += 1;
    }
    if input.is_empty() {
        usage();
        exit(2);
    }
    let src = match std::fs::read_to_string(&input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {}: {}", input, e);
            exit(1);
        }
    };
    let mut module = match tessel_ir::parse_module(&src) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {}", e);
            exit(1);
        }
    };
    // requested target, otherwise the target of the first GPU schedule in the module
    let target = target.or_else(|| {
        module
            .schedules
            .iter()
            .find_map(|s| tessel_codegen::gpu::Target::from_name(&s.target))
    });
    let target = match target {
        Some(t) => t,
        None => {
            eprintln!("error: no GPU schedule in the module and no --target");
            exit(1);
        }
    };
    // explicit target via --target: if no GPU schedule of the module carries
    // it (the .tes source declares only one), rewrite the target of the GPU
    // schedules: the emission choice belongs to the CLI.
    let explicit = target;
    if !module
        .schedules
        .iter()
        .any(|s| tessel_codegen::gpu::Target::from_name(&s.target) == Some(explicit))
    {
        let name = match explicit {
            tessel_codegen::gpu::Target::Vulkan => "vulkan",
            tessel_codegen::gpu::Target::Cuda => "cuda",
            tessel_codegen::gpu::Target::Metal => "metal",
        };
        for s in module.schedules.iter_mut() {
            if tessel_codegen::gpu::Target::from_name(&s.target).is_some() {
                s.target = name.to_string();
            }
        }
    }
    match tessel_codegen::gpu::generate(&module, target) {
        Ok(art) => {
            let out = if output.is_empty() {
                input.replace(".tir", &format!(".{}", art.ext))
            } else {
                output
            };
            match std::fs::write(&out, &art.bytes) {
                Ok(_) => println!(
                    "gpu[{}]: kernel `{}` -> {} ({} bytes)",
                    match art.target {
                        tessel_codegen::gpu::Target::Vulkan => "vulkan",
                        tessel_codegen::gpu::Target::Cuda => "cuda",
                        tessel_codegen::gpu::Target::Metal => "metal",
                    },
                    art.kernel,
                    out,
                    art.bytes.len()
                ),
                Err(e) => {
                    eprintln!("error: cannot write {}: {}", out, e);
                    exit(1);
                }
            }
        }
        Err(e) => {
            eprintln!("error[E-GPU]: {}", e);
            exit(1);
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(|s| s.as_str()) == Some("gpu") {
        run_gpu(&argv[2..]);
        return;
    }
    let mut input = String::new();
    let mut output = String::new();
    let mut wasm_exports: Vec<String> = Vec::new();
    let mut i = 1;
    while i < argv.len() {
        let a = argv[i].clone();
        match a.as_str() {
            "-o" => {
                i += 1;
                output = argv.get(i).cloned().unwrap_or_default();
            }
            "--wasm" => {
                // --wasm [name]: without a name, exports all the tir fns
                let next = argv.get(i + 1).cloned();
                match next {
                    Some(n) if !n.starts_with('-') => {
                        wasm_exports.push(n);
                        i += 1;
                    }
                    _ => {}
                }
            }
            "--help" | "-h" => {
                usage();
                exit(0);
            }
            s if input.is_empty() => input = s.to_string(),
            s => {
                eprintln!("unknown argument: {}", s);
                usage();
                exit(2);
            }
        }
        i += 1;
    }
    if input.is_empty() {
        usage();
        exit(2);
    }
    let src = match std::fs::read_to_string(&input) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {}: {}", input, e);
            exit(1);
        }
    };
    if !wasm_exports.is_empty() || std::env::args().any(|a| a == "--wasm") {
        let exports: Vec<String> = wasm_exports;
        match tessel_ir::parse_module(&src) {
            Ok(module) => match tessel_codegen::wasm::generate_wasm(&module, &exports) {
                Ok(bytes) => {
                    let out = if output.is_empty() {
                        input.replace(".tir", ".wasm")
                    } else {
                        output
                    };
                    match std::fs::write(&out, bytes) {
                        Ok(_) => println!("wrote {}", out),
                        Err(e) => {
                            eprintln!("error: cannot write {}: {}", out, e);
                            exit(1);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("error[E-WASM]: {}", e);
                    exit(1);
                }
            },
            Err(e) => {
                eprintln!("error: {}", e);
                exit(1);
            }
        }
        // --wasm does not go through LLVM
        return;
    }
    match tessel_ir::parse_module(&src) {
        Ok(module) => match tessel_codegen::generate_ll(&module) {
            Ok(ll) => {
                let out = if output.is_empty() {
                    input.replace(".tir", ".ll")
                } else {
                    output
                };
                match std::fs::write(&out, ll) {
                    Ok(_) => {
                        println!("wrote {}", out);
                        // wasm32 target: if some fns carry the Wasm effect,
                        // also emit the .wasm module next to the .ll
                        let has_wasm = module
                            .fns
                            .iter()
                            .any(|f| f.effects.iter().any(|e| e.eq_ignore_ascii_case("wasm")));
                        if has_wasm {
                            match tessel_codegen::wasm::generate_wasm(&module, &[]) {
                                Ok(bytes) => {
                                    let wout = if out.ends_with(".ll") {
                                        out.replace(".ll", ".wasm")
                                    } else {
                                        format!("{}.wasm", out)
                                    };
                                    match std::fs::write(&wout, bytes) {
                                        Ok(_) => println!("wrote {}", wout),
                                        Err(e) => eprintln!("warning: cannot write {}: {}", wout, e),
                                    }
                                }
                                Err(e) => eprintln!("warning: wasm: {}", e),
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("error: cannot write {}: {}", out, e);
                        exit(1);
                    }
                }
            }
            Err(e) => {
                eprintln!("error[E-CODEGEN]: {}", e);
                exit(1);
            }
        },
        Err(e) => {
            eprintln!("error: {}", e);
            exit(1);
        }
    }
}
