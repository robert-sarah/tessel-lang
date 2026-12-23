(* Phase 5 R2 : performance report (estimate vs promise ; measured by the
   tesselc driver via the --bench harness of the generated binary). *)

open Ast

let line_of (env : Resolve.env) (k : kernel) : string =
  let s = Hashtbl.find_opt env.schedules k.kname in
  let est = Perf_estimator.estimate env k s in
  Printf.sprintf
    "%s: estimate %.0f GFLOPS (%.1f ms, %.1f GB/s) [vec %d, tile %d, threads %b] ; calibrated backend : %.2f GFLOPS (theoretical %.0f)"
    k.kname
    est.Perf_estimator.gflops est.Perf_estimator.time_ms est.Perf_estimator.bw_gos
    (Perf_estimator.vec_of s) (Perf_estimator.tile_of s) (Perf_estimator.threads_of s)
    est.Perf_estimator.gflops_backend est.Perf_estimator.gflops_theoretical

let run (env : Resolve.env) : unit =
  List.iter
    (function
      | KItem k when k.kperf <> [] -> print_endline (line_of env k)
      | _ -> ())
    env.items
