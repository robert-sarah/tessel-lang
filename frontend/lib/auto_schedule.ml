(* Phase 5 R4 : auto-scheduling.
   1. Analysis : loop type (matmul = sum, stencil = i±1/j±1 accesses),
      data size, access patterns.
   2. Search : tiles {16, 32, 64, 128} × vectorize {4, 8, 16} ×
      order {row_major, column_major} × parallelize {threads, none}.
   3. Evaluation : analytical model (perf_estimator).
   4. Selection : best estimate.
   5. Cache : JSON in $TESSEL_CACHE_DIR (default build/schedule-cache),
      key kernel-dims-TARGET (e.g. matmul-1024x1024-aarch64.json) ; read
      before the search, written after. The target comes from the --target
      CLI flag : cpu (real AVX2), aarch64 (NEON 4xf32), vulkan/cuda/metal
      (GPU tile 32x32 shared), wasm (vectorize 4, parallelize none).
   6. --auto-profile : (tile × vectorize) variants described in
      build/.auto-profile.json ; the actual measurement is orchestrated by
      bin/main.ml (backend + llc + clang, then running each binary). *)

open Ast

open Schedule_value

type mode = Auto | Search of int | Profile | None_

(* compilation target : cpu | aarch64 | vulkan | cuda | metal | wasm *)
let valid_targets = [ "cpu"; "aarch64"; "vulkan"; "cuda"; "metal"; "wasm" ]

(* result dimensions (symbol → bench size 1024) *)
let dims_key (k : kernel) : string =
  let dims =
    match k.kret with
    | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
      List.map (function DLit n -> n | _ -> Perf_estimator.default_dim) t.dims
    | _ -> [ Perf_estimator.default_dim ]
  in
  String.concat "x" (List.map string_of_int dims)

(* target suffix for the cache key : avx2/noavx2 for cpu *)
let target_key (target : string) : string =
  if target = "cpu" then (if Perf.has_avx2 () then "avx2" else "noavx2")
  else target

let arch_key_of (target : string) (k : kernel) : string =
  Printf.sprintf "%s-%s" (dims_key k) (target_key target)

let cache_dir (root : string) : string =
  match Sys.getenv_opt "TESSEL_CACHE_DIR" with
  | Some d -> d
  | None -> Filename.concat root "build/schedule-cache"

let cache_path (root : string) (kname : string) (target : string) (k : kernel) : string =
  Filename.concat (cache_dir root)
    (Printf.sprintf "%s-%s.json" kname (arch_key_of target k))

(* --- body analysis ------------------------------------------------------- *)

let rec has_stencil (e : expr) : bool =
  match e with
  | EIndex (_, idxs, _) ->
    List.exists
      (function
        | IBin ((Add | Sub), _, _) -> true
        | _ -> false)
      idxs
  | EBin (_, a, b, _) -> has_stencil a || has_stencil b
  | EUn (_, a, _) -> has_stencil a
  | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.exists has_stencil args
  | EMethod (r, _, args, _) -> has_stencil r || List.exists has_stencil args
  | ESum { body; _ } -> has_stencil body
  | _ -> false

let rec any_expr (f : expr -> bool) (e : expr) : bool =
  f e
  ||
  match e with
  | EBin (_, a, b, _) -> any_expr f a || any_expr f b
  | EUn (_, a, _) -> any_expr f a
  | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.exists (any_expr f) args
  | EMethod (r, _, args, _) -> any_expr f r || List.exists (any_expr f) args
  | EIndex (_, _, _) -> false
  | ESum { body; _ } -> any_expr f body
  | ECast (_, a, _) -> any_expr f a
  | EQuestion (a, _) -> any_expr f a
  | EStructLit (_, fs, _) -> List.exists (fun (_, e) -> any_expr f e) fs
  | _ -> false

let rec any_stmt_expr (f : expr -> bool) (sts : stmt list) : bool =
  List.exists
    (fun s ->
      match s with
      | SOut (_, e, _) -> any_expr f e
      | SExpr (e, _) -> any_expr f e
      | SLet (_, _, e, _) -> any_expr f e
      | SIf (c, a, b, _) -> any_expr f c || any_stmt_expr f a || any_stmt_expr f b
      | SWhile (c, bl, _) -> any_expr f c || any_stmt_expr f bl
      | SLoop (bl, _) -> any_stmt_expr f bl
      | SReturn (Some e, _) -> any_expr f e
      | SMatch (scrut, arms, _) ->
        any_expr f scrut
        || List.exists (fun (_, bl, _) -> any_stmt_expr f bl) arms
      | SHandle { hin; _ } | SSchedHandle { hin; _ } -> any_stmt_expr f hin
      | SUnsafe (bl, _) -> any_stmt_expr f bl
      | _ -> false)
    sts

(* --- generation (target-dependent) ---------------------------------------- *)

let dummy : loc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 }

(* fields typed by analysis, adapted to the target *)
let analyse ~(target : string) (k : kernel) : sched_field list =
  let ret_dims =
    match k.kret with
    | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) -> List.length t.dims
    | _ -> 1
  in
  let elems =
    Perf_estimator.prod
      (List.map
         (function DLit n -> n | _ -> Perf_estimator.default_dim)
         (match k.kret with
          | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) -> t.dims
          | _ -> [ DLit Perf_estimator.default_dim ]))
  in
  let is_matmul = Perf_estimator.has_sum k.kbody in
  let is_stencil = any_stmt_expr has_stencil k.kbody in
  let gpu = target = "vulkan" || target = "cuda" || target = "metal" in
  let fields =
    if gpu then begin
      (* GPU schedule : tile (32, 32), shared depending on data size *)
      [ FTile (TLit [ 32; 32 ], dummy);
        FShared (elems > 4096, dummy);
        FParallelize (false, dummy) ]
    end
    else if target = "wasm" then begin
      (* wasm : vectorize 4 (SIMD128 4xf32), parallelize none *)
      if is_matmul || ret_dims >= 2 then
        [ FTile (TLit [ 32; 32 ], dummy); FVectorize (4, dummy);
          FParallelize (false, dummy) ]
      else [ FVectorize (4, dummy); FParallelize (false, dummy) ]
    end
    else if target = "aarch64" then begin
      (* NEON : 4 f32 lanes, no AVX *)
      if is_matmul then [ FTile (TLit [ 64; 64 ], dummy); FVectorize (4, dummy) ]
      else if is_stencil then [ FTile (TLit [ 32; 32 ], dummy); FVectorize (4, dummy) ]
      else if ret_dims >= 2 then [ FTile (TLit [ 32; 32 ], dummy); FVectorize (4, dummy) ]
      else [ FVectorize (4, dummy) ]
    end
    else if is_matmul then [ FTile (TLit [ 64; 64 ], dummy); FVectorize (16, dummy) ]
    else if is_stencil then [ FTile (TLit [ 32; 32 ], dummy); FVectorize (8, dummy) ]
    else if ret_dims >= 2 then [ FTile (TLit [ 32; 32 ], dummy); FVectorize (8, dummy) ]
    else [ FVectorize (8, dummy) ]
  in
  let fields =
    (* threads on cpu/aarch64 if enough data ; never GPU/wasm *)
    if (target = "cpu" || target = "aarch64") && elems > 1024
       && not (List.exists (function FParallelize _ -> true | _ -> false) fields)
    then FParallelize (true, dummy) :: fields
    else fields
  in
  if is_stencil then FBoundary (Clamp, dummy) :: fields else fields

(* search : enumerates the grid and returns the best field set
   (full search only for the cpu target) *)
let search_best ~(target : string) (k : kernel) : sched_field list * float =
  if target <> "cpu" then (analyse ~target k, 0.0)
  else begin
    let best = ref (analyse ~target k) in
    let best_est = ref (-1.0) in
    List.iter
      (fun tile ->
        List.iter
          (fun vec ->
            List.iter
              (fun thr ->
                let est =
                  Perf_estimator.est_gflops ~vec ~threads:thr ~tile
                in
                if est > !best_est then begin
                  best_est := est;
                  let base = analyse ~target k in
                  let base =
                    List.filter (function FTile _ | FVectorize _ | FParallelize _ -> false | _ -> true) base
                  in
                  best :=
                    FTile (TLit [ tile; tile ], dummy)
                    :: FVectorize (vec, dummy)
                    :: FParallelize (thr, dummy)
                    :: base
                end)
              [ false; true ])
          [ 4; 8; 16 ])
      [ 16; 32; 64; 128 ];
    (!best, !best_est)
  end

(* --- cache JSON ------------------------------------------------------------ *)

let cache_write (root : string) (kname : string) (target : string) (k : kernel)
    (fields : sched_field list) : unit =
  let dir = cache_dir root in
  (try Sys.mkdir dir 0o755 with _ -> ());
  let f_of (f : sched_field) : string =
    match f with
    | FTile (TLit d, _) ->
      Printf.sprintf "\"tile\": [%s]" (String.concat ", " (List.map string_of_int d))
    | FVectorize (v, _) -> Printf.sprintf "\"vectorize\": %d" v
    | FParallelize (b, _) -> Printf.sprintf "\"parallelize\": \"%s\"" (if b then "threads" else "none")
    | FOrder (RowMajor, _) -> "\"order\": \"row_major\""
    | FOrder (ColumnMajor, _) -> "\"order\": \"column_major\""
    | FBoundary (Clamp, _) -> "\"boundary\": \"clamp\""
    | FBoundary (ZeroPad, _) -> "\"boundary\": \"zero_pad\""
    | FShared (b, _) -> Printf.sprintf "\"shared\": %b" b
    | FTarget (t, _) -> Printf.sprintf "\"target\": \"%s\"" t
    | _ -> "(\"ignored\": 0)"
  in
  let body = String.concat ",\n  " (List.map f_of fields) in
  let path = cache_path root kname target k in
  let oc = open_out path in
  Printf.fprintf oc "{\n  \"kernel\": \"%s\",\n  \"config\": \"%s\",\n  %s\n}\n"
    kname (arch_key_of target k) body;
  close_out oc

(* cache read : stored fields (write order preserved) or None *)
let cache_read (root : string) (kname : string) (target : string) (k : kernel)
  : sched_field list option =
  let path = cache_path root kname target k in
  if not (Sys.file_exists path) then None
  else
    try
      let ic = open_in path in
      let kvs = ref [] in
      (try
         while true do
           let l = String.trim (input_line ic) in
           if String.length l > 4 && l.[0] = '"' then begin
             match String.index_opt l ':' with
             | Some i ->
               let key = String.sub l 1 (i - 2) in
               let v =
                 String.trim (String.sub l (i + 1) (String.length l - i - 1)) in
               let v =
                 if v <> "" && v.[String.length v - 1] = ','
                 then String.trim (String.sub v 0 (String.length v - 1))
                 else v in
               let v =
                 (* JSON value "xxx" → xxx *)
                 if String.length v >= 2 && v.[0] = '"'
                    && v.[String.length v - 1] = '"'
                 then String.sub v 1 (String.length v - 2)
                 else v in
               if key <> "kernel" && key <> "config" then
                 kvs := (key, v) :: !kvs
             | None -> ()
           end
         done
       with End_of_file -> ());
      close_in ic;
      let kvs = List.rev !kvs in
      if kvs = [] then None else Some (Schedule_value.fields_of_strings kvs)
    with _ -> None

(* --- --auto-profile : variants to measure ---------------------------------- *)

(* subset tile 16/32/64/128 × vectorize 4/8/16 *)
let profile_variants () : (string * (string * string) list) list =
  [ "tile16_vec4", [ ("tile", "16"); ("vectorize", "4"); ("parallelize", "threads") ];
    "tile32_vec4", [ ("tile", "32"); ("vectorize", "4"); ("parallelize", "threads") ];
    "tile32_vec8", [ ("tile", "32"); ("vectorize", "8"); ("parallelize", "threads") ];
    "tile64_vec8", [ ("tile", "64"); ("vectorize", "8"); ("parallelize", "threads") ];
    "tile64_vec16", [ ("tile", "64"); ("vectorize", "16"); ("parallelize", "threads") ];
    "tile128_vec16", [ ("tile", "128"); ("vectorize", "16"); ("parallelize", "threads") ] ]

let profile_json_file = "build/.auto-profile.json"

(* variants file consumed by bin/main.ml (frontend measurement) or by
   the tesselc driver if the tools are unavailable *)
let write_profile_json (kname : string)
    (variants : (string * (string * string) list) list) : unit =
  (try Sys.mkdir "build" 0o755 with _ -> ());
  let oc = open_out profile_json_file in
  Printf.fprintf oc "{\n  \"kernel\": \"%s\",\n  \"variants\": [\n" kname;
  List.iteri
    (fun i (label, fields) ->
      let f_of (k, v) =
        if k = "tile" then Printf.sprintf "\"tile\": [%s]" v
        else if k = "parallelize" then Printf.sprintf "\"parallelize\": \"%s\"" v
        else Printf.sprintf "\"%s\": %s" k v
      in
      Printf.fprintf oc "    { \"label\": \"%s\", \"schedule\": {%s} }%s\n"
        label (String.concat ", " (List.map f_of fields))
        (if i + 1 < List.length variants then "," else ""))
    variants;
  Printf.fprintf oc "  ]\n}\n";
  close_out oc

(* --- entry point -------------------------------------------------------- *)

let sched_record_of_fields (target : string) (fields : sched_field list) : srec =
  { starget = target; sfields = fields;
    sfallback = None }

let dummy_loc : loc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 }

let to_schedule_ast (kname : string) (r : srec) : schedule =
  { sname = kname; sfields = r.sfields; sloc = dummy_loc }

let run ~(root : string) ~(target : string) ~(mode : mode) (env : Resolve.env) : unit =
  List.iter
    (function
      | KItem k when not (Hashtbl.mem env.schedules k.kname) ->
        let t0 = Sys.time () in
        let cached =
          match mode with
          | Auto -> cache_read root k.kname target k
          | _ -> None
        in
        let fields, hit =
          match cached with
          | Some f -> (f, true)
          | None ->
            (match mode with
             | Search _ -> fst (search_best ~target k)
             | Auto | Profile | None_ -> analyse ~target k),
            false
        in
        let elapsed = Sys.time () -. t0 in
        let r = sched_record_of_fields target fields in
        let s = to_schedule_ast k.kname r in
        Hashtbl.replace env.schedules k.kname s;
        env.items <- SItem s :: env.items;
        if not hit then cache_write root k.kname target k fields;
        let msg =
          match mode with
          | Auto ->
            if hit && target <> "cpu" then
              (* cache hit on a non-cpu target : distinct message,
                 zero exploration time (5.4.6) *)
              Printf.sprintf "auto-generated schedule (cache %s, exploration 0.00s): %s"
                (Filename.basename (cache_path root k.kname target k)) (to_string r)
            else
              (* cpu cache hit : identical fields, unchanged message *)
              Printf.sprintf "auto-generated schedule: %s" (to_string r)
          | Search budget ->
            Printf.sprintf
              "auto-generated schedule (search mode, budget %ds, exploration %.2fs) : %s"
              budget elapsed (to_string r)
          | Profile ->
            Printf.sprintf
              "auto-generated schedule (profile mode, analysis %.2fs) : %s"
              elapsed (to_string r)
          | None_ -> ""
        in
        if msg <> "" then print_endline msg
      | _ -> ())
    env.items
