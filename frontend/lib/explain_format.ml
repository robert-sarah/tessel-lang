(* Phase 5 R1 : formats of the explanation — text tree + JSON. *)

open Ast

let fmt_float (f : float) : string =
  if f >= 10.0 then Printf.sprintf "%.0f" f
  else if f >= 1.0 then Printf.sprintf "%.1f" f
  else Printf.sprintf "%.2f" f

let json_escape (s : string) : string =
  let b = Buffer.create (String.length s) in
  String.iter
    (fun c ->
      match c with
      | '"' -> Buffer.add_string b "\\\""
      | '\\' -> Buffer.add_string b "\\\\"
      | '\n' -> Buffer.add_string b "\\n"
      | c -> Buffer.add_char b c)
    s;
  Buffer.contents b

let json_str (s : string) : string = Printf.sprintf "\"%s\"" (json_escape s)

(* --- text (tree) ---------------------------------------------------------- *)

let text_of (e : Explain.explain) : string =
  let b = Buffer.create 1024 in
  Buffer.add_string b (Printf.sprintf "kernel %s\n" e.Explain.ename);
  Buffer.add_string b "├─ shape inference\n";
  List.iter
    (fun (n, t, note) ->
      Buffer.add_string b (Printf.sprintf "│ ├─ %s : %s → %s\n" n t note))
    e.Explain.eshapes;
  Buffer.add_string b "│\n├─ schedule\n";
  List.iter
    (fun (field, value, _reason) ->
      Buffer.add_string b (Printf.sprintf "│ ├─ %s\n│ │  └─ reason : %s\n" field value))
    e.Explain.esched;
  Buffer.add_string b "│\n├─ applied optimizations\n";
  List.iter
    (fun (n, d) ->
      Buffer.add_string b (Printf.sprintf "│ ├─ %s : %s\n" n d))
    e.Explain.eoptims;
  Buffer.add_string b "│\n├─ performance estimate\n";
  Buffer.add_string b
    (Printf.sprintf "│ ├─ memory : %.1f MiB\n" e.Explain.eest.Perf_estimator.mem_mib);
  Buffer.add_string b
    (Printf.sprintf "│ ├─ flops : %.1f GFLOP (%d elements × depth %d)\n"
       e.Explain.eest.Perf_estimator.gflop_total e.Explain.eest.Perf_estimator.iters
       e.Explain.eest.Perf_estimator.depth);
  Buffer.add_string b
    (Printf.sprintf "│ ├─ memory bandwidth : %.1f GB/s\n" e.Explain.eest.Perf_estimator.bw_gos);
  Buffer.add_string b
    (Printf.sprintf "│ └─ estimate : %.0f GFLOPS (%.1f ms)\n"
       e.Explain.eest.Perf_estimator.gflops e.Explain.eest.Perf_estimator.time_ms);
  Buffer.add_string b "│\n└─ rejected alternatives\n";
  List.iter
    (fun (alt, estf) ->
      Buffer.add_string b (Printf.sprintf "  ├─ %s : estimate %.0f GFLOPS\n" alt estf))
    e.Explain.ealts;
  List.iter
    (fun (p : perf_promise) ->
      Buffer.add_string b
        (Printf.sprintf "  └─ promise : >= %.0f %s (%s)%s\n"
           p.pv p.punit (String.concat ", " p.ptarget)
           (match p.pcond with Some c -> " where " ^ c | None -> "")))
    e.Explain.epromises;
  Buffer.contents b

(* --- JSON ----------------------------------------------------------------- *)

let json_of (es : Explain.explain list) : string =
  let b = Buffer.create 2048 in
  Buffer.add_string b "[\n";
  List.iteri
    (fun i (e : Explain.explain) ->
      if i > 0 then Buffer.add_string b ",\n";
      Buffer.add_string b (Printf.sprintf "  {\"kernel\": %s,\n" (json_str e.Explain.ename));
      Buffer.add_string b "   \"shape_inference\": [";
      List.iteri
        (fun j (n, t, note) ->
          if j > 0 then Buffer.add_string b ", ";
          Buffer.add_string b
            (Printf.sprintf "{\"name\": %s, \"ty\": %s, \"note\": %s}"
               (json_str n) (json_str t) (json_str note)))
        e.Explain.eshapes;
      Buffer.add_string b "],\n   \"schedule\": [";
      List.iteri
        (fun j (field, value, reason) ->
          if j > 0 then Buffer.add_string b ", ";
          Buffer.add_string b
            (Printf.sprintf "{\"field\": %s, \"value\": %s, \"reason\": %s}"
               (json_str field) (json_str value) (json_str reason)))
        e.Explain.esched;
      Buffer.add_string b "],\n   \"optimizations\": [";
      List.iteri
        (fun j (n, d) ->
          if j > 0 then Buffer.add_string b ", ";
          Buffer.add_string b
            (Printf.sprintf "{\"name\": %s, \"detail\": %s}" (json_str n) (json_str d)))
        e.Explain.eoptims;
      Buffer.add_string b
        (Printf.sprintf
           "],\n   \"perf\": {\"gflops_est\": %s, \"gflops_backend\": %s, \"gflops_theoretical\": %s, \"gflop_total\": %s, \"time_ms\": %s, \"mem_mib\": %s, \"bw_gos\": %s},\n"
           (fmt_float e.Explain.eest.Perf_estimator.gflops)
           (fmt_float e.Explain.eest.Perf_estimator.gflops_backend)
           (fmt_float e.Explain.eest.Perf_estimator.gflops_theoretical)
           (fmt_float e.Explain.eest.Perf_estimator.gflop_total)
           (fmt_float e.Explain.eest.Perf_estimator.time_ms)
           (fmt_float e.Explain.eest.Perf_estimator.mem_mib)
           (fmt_float e.Explain.eest.Perf_estimator.bw_gos));
      Buffer.add_string b "   \"alternatives\": [";
      List.iteri
        (fun j (alt, estf) ->
          if j > 0 then Buffer.add_string b ", ";
          Buffer.add_string b
            (Printf.sprintf "{\"alt\": %s, \"est\": %s}" (json_str alt) (fmt_float estf)))
        e.Explain.ealts;
      Buffer.add_string b "],\n   \"promises\": [";
      List.iteri
        (fun j (p : perf_promise) ->
          if j > 0 then Buffer.add_string b ", ";
          Buffer.add_string b
            (Printf.sprintf "{\"value\": %s, \"unit\": %s, \"target\": %s}"
               (fmt_float p.pv) (json_str p.punit)
               (json_str (String.concat ", " p.ptarget))))
        e.Explain.epromises;
      Buffer.add_string b "]}")
    es;
  Buffer.add_string b "\n]\n";
  Buffer.contents b
