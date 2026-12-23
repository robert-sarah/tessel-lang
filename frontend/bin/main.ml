(* Driver CLI : tesselc-frontend file.tes -o file.tir
   Checks the extension (.tes -> otherwise E-FILE-001), chains the passes :
   lex -> parse -> resolve -> shape -> types -> effects -> ownership
   -> schedule_check -> emit .tir. Errors are pedagogical. *)

open Tesselc
open Tesselc.Ast

let usage =
  "usage: tesselc-frontend <file.tes> [-o <file.tir|-] | --check]\n"

let check_extension path =
  let ext = Filename.extension path in
  if ext <> ".tes" then
    Error.raise_
      (Error.mk_at ~code:Error.e_file
         ~msg:"wrong file extension"
         ~file:path ~line:1 ~col:1 ~end_line:1 ~end_col:(String.length path + 1)
         ~expected:(Some (".tes", "Tessel source files use `.tes`"))
         ~found:(Some (ext, "found this extension"))
         ~hints:[Printf.sprintf "rename to `%s`"
                   (Filename.remove_extension path ^ ".tes")] ())

(* Phase 5 : options de compilation (auto-schedule, explain, perf) *)
type p5opts = {
  auto : bool;              (* --auto : shows the auto-generated schedules *)
  auto_search : int;        (* --auto-search=Ns : budget de recherche (s) *)
  auto_profile : bool;      (* --auto-profile *)
  target : string;          (* --target=<t> : cpu|aarch64|vulkan|cuda|metal|wasm *)
  schedule_file : string;   (* --schedule-file=F *)
  explain : bool;           (* --explain *)
  why : string;             (* --why "vectorize: 8" *)
  json : bool;              (* --json *)
  diff : bool;              (* --diff *)
}

let default_p5opts =
  { auto = false; auto_search = 0; auto_profile = false; target = "cpu";
    schedule_file = ""; explain = false; why = ""; json = false; diff = false }

let compile ?(check_only = false) ?(opts = default_p5opts)
  (path : string) : string option =
  check_extension path;
  let prog = Parse_driver.parse_file path in
  let prog = Comptime_eval.run_consts (Macro_expand.run prog) in
  let env = Resolve.run ~file:path prog in
  Shape.run env;
  Types.run env;
  Pipeline_check.run env;
  Match_check.run env;
  Phase4_check.run env;
  (* --schedule-file : charge un schedule depuis un fichier .sched *)
  if opts.schedule_file <> "" then begin
    let ic = open_in opts.schedule_file in
    let fields = ref [] in
    (try
       while true do
         let l = input_line ic |> String.trim in
         if l <> "" && not (String.length l > 7 && String.sub l 0 7 = "kernel:") then begin
           match String.index_opt l ':' with
           | Some i ->
             let k = String.trim (String.sub l 0 i) in
             let v = String.trim (String.sub l (i + 1) (String.length l - i - 1)) in
             fields := (k, v) :: !fields
           | None -> ()
         end
       done
     with End_of_file -> ());
    close_in ic;
    let sfields = Schedule_value.fields_of_strings (List.rev !fields) in
    let target =
      match List.assoc_opt "target" !fields with
      | Some t -> String.lowercase_ascii t
      | None -> "cpu"
    in
    (* apply to all kernels without a declared schedule *)
    List.iter
      (function
        | KItem k when not (Hashtbl.mem env.schedules k.kname) ->
          let r = { Schedule_value.starget = target;
                    sfields = sfields; sfallback = None } in
          let s = { sname = k.kname; sfields = sfields; sloc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 } } in
          Hashtbl.replace env.schedules k.kname s;
          env.items <- SItem s :: env.items;
          let _ = r in ()
        | _ -> ())
      env.items
  end;
  (* R3 : resolve the handle ... with s (schedule values) *)
  let resolved = Schedule_infer.infer_fns env env.items in
  List.iter
    (fun (kname, r) ->
      let s = { sname = kname; sfields = r.Schedule_value.sfields;
                sloc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 } } in
      Hashtbl.replace env.schedules kname s;
      env.items <- SItem s :: env.items)
    resolved;
  (* dedup : one schedule per kernel — the resolved one (added last) wins
     over the auto-generated one, which itself wins over a source duplicate *)
  let seen = Hashtbl.create 8 in
  let kept =
    List.filter
      (function
        | SItem s ->
          if Hashtbl.mem seen s.sname then false
          else begin Hashtbl.add seen s.sname (); true end
        | _ -> true)
      (List.rev env.items)
    |> List.rev
  in
  env.items <- kept;
  (* R4 : auto-scheduling of kernels without a declared schedule *)
  let root = "." in
  let mode =
    if opts.auto_profile then Auto_schedule.Profile
    else if opts.auto_search > 0 then Auto_schedule.Search opts.auto_search
    else if opts.auto then Auto_schedule.Auto
    else Auto_schedule.None_
  in
  Auto_schedule.run ~root ~target:opts.target ~mode env;
  (* --auto-profile : real measurement of the variants (backend + llc + clang,
     then running each binary once ; we keep the min) *)
  if opts.auto_profile then begin
    (* backend / llc / clang resolution: env var, then well-known
       locations, then PATH (see tools/tesselc for the same logic) *)
    let pick ?(env_var="TESSEL_BACKEND") (cands : string list) : string =
      match Sys.getenv_opt env_var with
      | Some p when Sys.file_exists p -> p
      | _ ->
        let rec go = function
          | [] -> "llc"
          | c :: rest -> if Sys.file_exists c then c else go rest
        in
        go cands
    in
    let backend =
      pick ~env_var:"TESSEL_BACKEND"
        [ "/home/z/my-project/.toolchain/cargo-target/release/tesselc-backend";
          "backend/target/release/tesselc-backend";
          "backend/target/release/tessel-cli" ]
    in
    let llc =
      pick ~env_var:"LLC_BIN"
        [ "/home/z/my-project/.toolchain/root/usr/lib/llvm-19/bin/llc";
          "llc" ]
    in
    let clang =
      pick ~env_var:"CLANG_BIN"
        [ "/home/z/my-project/.toolchain/root/usr/lib/llvm-19/bin/clang";
          "clang" ]
    in
    let variants = Auto_schedule.profile_variants () in
    (try Sys.mkdir "build" 0o755 with _ -> ());
    let best = ref None in
    let measured = ref 0 in
    let set_sched kname sfields =
      let s = { sname = kname; sfields = sfields;
                sloc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 } } in
      env.items <-
        List.filter (function SItem s2 -> s2.sname <> kname | _ -> true) env.items;
      env.items <- SItem s :: env.items;
      Hashtbl.replace env.schedules kname s
    in
    List.iter
      (fun (label, fields) ->
        try
          let sfields = Schedule_value.fields_of_strings fields in
          List.iter
            (function KItem k -> set_sched k.kname sfields | _ -> ())
            env.items;
          let tir = Emit_ir.emit { items = env.items } in
          let tf = Printf.sprintf "build/.prof_%s.tir" label in
          let objf = Printf.sprintf "build/.prof_%s.o" label in
          let asm = Printf.sprintf "build/.prof_%s.s" label in
          let bin = Printf.sprintf "build/.prof_%s_bin" label in
          let oc = open_out tf in output_string oc tir; close_out oc;
          if Sys.file_exists backend && Sys.file_exists llc && Sys.file_exists clang
             && Sys.command (Printf.sprintf "%s %s -o %s" backend tf objf) = 0
             && Sys.command (Printf.sprintf "%s %s -o %s" llc objf asm) = 0
             && Sys.command (Printf.sprintf "%s %s -o %s -O2 -no-pie -lpthread -lm" clang asm bin) = 0
          then begin
            let t0 = Sys.time () in
            let _ = Sys.command ("./" ^ bin ^ " >/dev/null 2>&1") in
            let dt = Sys.time () -. t0 in
            incr measured;
            (match !best with
             | Some (bt, _) when dt >= bt -> ()
             | _ -> best := Some (dt, label))
          end
        with _ -> ())
      variants;
    (match !best with
     | Some (dt, label) ->
       Printf.printf "auto-generated schedule (profile mode, %d measured variants, best %.2fms) : %s\n"
         !measured (dt *. 1000.0) label
     | None ->
       Printf.printf "auto-generated schedule (profile mode, %d measured variants) : backend/llc/clang toolchain unavailable\n"
         !measured);
    flush stdout
  end;
  Phase3_lower.run env;
  Effects.run env;
  Ownership.run env;
  Schedule_check.run env;
  (* R2 : checking of performance promises *)
  Perf_check.run env;
  (* R1 : explain *)
  if opts.explain || opts.why <> "" then begin
    let explains = Explain.run env in
    if opts.why <> "" then
      List.iter print_endline (Explain.why explains opts.why)
    else if opts.json then
      print_string (Explain_format.json_of explains)
    else
      List.iter (fun e -> print_string (Explain_format.text_of e)) explains;
    (* --diff : compare with the last compilation *)
    if opts.diff then begin
      let cache = "build/.explain-last.json" in
      if Sys.file_exists cache then begin
        let ic = open_in cache in
        let n = in_channel_length ic in
        let old = really_input_string ic n in
        close_in ic;
        print_string (Explain_diff.diff old explains)
      end;
      let oc = open_out cache in
      output_string oc (Explain_format.json_of explains);
      close_out oc
    end;
    exit 0
  end;
  (* remove schedule values from the tir (pure compile-time) *)
  let is_sched_expr (e : expr) : bool =
    match e with
    | ESched _ | ESchedPipe _ | ESchedDefault _ | ESchedComb _ -> true
    | _ -> false
  in
  let strip (sts : stmt list) : stmt list =
    List.concat_map
      (fun s ->
        match s with
        | SLet (_, _, rhs, _) when is_sched_expr rhs -> []
        | SSchedHandle { hin; _ } -> hin
        | s -> [ s ])
      sts
  in
  let items =
    List.map
      (function
        | FItem f -> FItem { f with fbody = strip f.fbody }
        | other -> other)
      env.items
  in
  if check_only then None
  else Some (Emit_ir.emit { items = items })

let main () =
  let args = Sys.argv in
  let file = ref "" in
  let out = ref "" in
  let check = ref false in
  let opts = ref default_p5opts in
  let set f v = opts := f !opts v in
  let i = ref 1 in
  while !i < Array.length args do
    (match args.(!i) with
     | "-o" when !i + 1 < Array.length args -> incr i; out := args.(!i)
     | "--check" -> check := true
     | "--auto" -> set (fun o v -> { o with auto = v }) true
     | s when String.length s > 14 && String.sub s 0 14 = "--auto-search=" ->
       (* duration with optional `s` suffix (e.g. 10s, 2s) or bare seconds *)
       let v = String.sub s 14 (String.length s - 14) in
       let v =
         if String.length v > 1 && v.[String.length v - 1] = 's'
         then String.sub v 0 (String.length v - 1)
         else v in
       (try set (fun o v -> { o with auto_search = v }) (int_of_string v)
        with _ -> ())
     | "--auto-profile" -> set (fun o v -> { o with auto_profile = v }) true
     | s when String.length s > 9 && String.sub s 0 9 = "--target=" ->
       set (fun o v -> { o with target = v }) (String.sub s 9 (String.length s - 9))
     | s when String.length s > 16 && String.sub s 0 16 = "--schedule-file=" ->
       set (fun o v -> { o with schedule_file = v }) (String.sub s 16 (String.length s - 16))
     | "--explain" -> set (fun o v -> { o with explain = v }) true
     | s when String.length s > 6 && String.sub s 0 6 = "--why=" ->
       set (fun o v -> { o with why = v }) (String.sub s 6 (String.length s - 6))
     | "--json" -> set (fun o v -> { o with json = v }) true
     | "--diff" -> set (fun o v -> { o with diff = v }) true
     | "--perf-check" | "--perf-bench" -> ()
     | "--help" | "-h" -> print_endline usage; exit 0
     | s when !file = "" -> file := s
     | s -> Printf.eprintf "unknown argument: %s\n%s" s usage; exit 2);
    incr i
  done;
  if !file = "" then begin
    prerr_endline usage;
    exit 2
  end;
  try
    match compile ~check_only:!check ~opts:!opts !file with
    | None -> exit 0
    | Some tir ->
      (match !out with
       | "-" -> print_string tir
       | "" ->
         let default = Filename.remove_extension !file ^ ".tir" in
         let oc = open_out default in
         output_string oc tir; close_out oc
       | path ->
         let oc = open_out path in
         output_string oc tir; close_out oc);
      exit 0
  with
  | Error.TesselError e ->
    prerr_string (Diagnostics.render ~color:false e);
    exit 1
  | Emit_ir.TirError m ->
    Printf.eprintf "error: .tir: %s\n" m;
    exit 1
  | Sys_error m ->
    Printf.eprintf "error: %s\n" m;
    exit 1

let () = main ()
