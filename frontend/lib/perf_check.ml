(* Phase 5 R2 : checking of performance promises at compile time.
   E-PERF-001 : estimate < promise, with proposed alternatives (hints). *)

open Ast

let e_perf = "E-PERF-001"

let sched_of (env : Resolve.env) (kname : string) : schedule option =
  Hashtbl.find_opt env.schedules kname

let run (env : Resolve.env) : unit =
  List.iter
    (function
      | KItem k when k.kperf <> [] ->
        let s = sched_of env k.kname in
        let est = Perf_estimator.estimate env k s in
        (* promise evaluated on the THEORETICAL value (schedule analysis),
           not on the backend-calibrated estimate *)
        let est = { est with Perf_estimator.gflops = est.Perf_estimator.gflops_theoretical } in
        List.iter
          (fun (p : perf_promise) ->
            (* conditional promise `where cpu.has_avx2` : evaluated on the
               REAL machine (detection via /proc/cpuinfo) ;
               TESSEL_FORCE_NOAVX2=1 forces cpu.has_avx2 = false → the code
               compiled here cannot keep the promise → E-PERF-001 *)
            if not (Perf.cond_true p.pcond) then begin
              let cond_s = match p.pcond with Some c -> c | None -> "?" in
              Error.raise_
                (Error.mk ~code:e_perf
                   ~msg:(Printf.sprintf
                           "performance promise not met: condition `where %s` is false on this machine (declared >= %.0f %s)"
                           cond_s p.pv p.punit)
                   ~loc:k.kloc
                   ~hints:[Printf.sprintf "this promise requires `%s` (detected via /proc/cpuinfo)" cond_s;
                           "TESSEL_FORCE_NOAVX2=1 forces cpu.has_avx2 = false for tests";
                           "compile on a machine with AVX2 or remove the `where` clause"]
                   ())
            end;
            let ok =
              match p.punit with
              | "GFLOPS" -> est.Perf_estimator.gflops >= p.pv
              | "ms" -> est.Perf_estimator.time_ms <= p.pv
              | "GB/s" -> est.Perf_estimator.bw_gos >= p.pv
              | _ -> true
            in
            if not ok then begin
              (* alternatives : neighboring tiles with the same vec/threads *)
              let vec = Perf_estimator.vec_of s in
              let thr = Perf_estimator.threads_of s in
              let alt (t : int) : float =
                Perf_estimator.est_gflops ~vec ~threads:thr ~tile:t
              in
              let hds =
                [ Printf.sprintf "try `schedule %s = CPU { tile: (64, 64) }` (estimated %.0f GFLOPS)"
                    k.kname (alt 64);
                  Printf.sprintf "try `%s --cpu=avx512` (doubling SIMD width)"
                    "tesselc build";
                  Printf.sprintf "relax to `Perf: >= %.0f %s`"
                    (est.Perf_estimator.gflops /. 10.0 |> floor |> ( *. ) 10.0)
                    p.punit ]
              in
              let got =
                match p.punit with
                | "GFLOPS" -> Printf.sprintf "estimated: %.0f GFLOPS (declared or auto schedule)" est.Perf_estimator.gflops
                | "ms" -> Printf.sprintf "estimated: %.1f ms" est.Perf_estimator.time_ms
                | "GB/s" -> Printf.sprintf "estimated: %.1f GB/s" est.Perf_estimator.bw_gos
                | u -> Printf.sprintf "estimated: ? %s" u
              in
              Error.raise_
                (Error.mk ~code:e_perf
                   ~msg:(Printf.sprintf "performance promise not met: promised >= %.0f %s, %s"
                           p.pv p.punit got)
                   ~loc:k.kloc
                   ~hints:hds ())
            end)
          k.kperf
      | _ -> ())
    env.items
