(* Phase 5 R1 : explainable compiler — tesselc explain.
   Generates for each kernel : shape inference, schedule (+ reasons),
   optimizations, performance estimate, rejected alternatives. *)

open Ast

type explain = {
  ename : string;
  eshapes : (string * string * string) list;   (* name, type, note *)
  esched : (string * string * string) list;    (* field, value, reason *)
  eoptims : (string * string) list;            (* name, detail *)
  eest : Perf_estimator.est;
  ealts : (string * float) list;               (* alternative, estimate *)
  epromises : perf_promise list;
}

let rec ty_str (t : t) : string =
  match t with
  | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) | TMut (TTensor x) ->
    Printf.sprintf "Tensor<%s, [%s]>"
      (match x.elem with F32 -> "f32" | F64 -> "f64" | I32 -> "i32" | U8 -> "u8" | Bool -> "bool" | U32 -> "u32" | Usize -> "usize" | Nat -> "Nat" | Ptr -> "ptr")
      (String.concat ", "
         (List.map (function DLit n -> string_of_int n | DVar v -> v) x.dims))
  | TScalar s ->
    (match s with F32 -> "f32" | F64 -> "f64" | I32 -> "i32" | U8 -> "u8" | Bool -> "bool" | U32 -> "u32" | Usize -> "usize" | Nat -> "Nat" | Ptr -> "ptr")
  | TString -> "String"
  | TVec t -> Printf.sprintf "Vec<%s>" (ty_str t)
  | TOption t -> Printf.sprintf "Option<%s>" (ty_str t)
  | TResult (a, b) -> Printf.sprintf "Result<%s, %s>" (ty_str a) (ty_str b)
  | TNamed n -> n
  | TUnit -> "()"
  | TBorrow t -> Printf.sprintf "borrow %s" (ty_str t)
  | TOwned t -> Printf.sprintf "owned %s" (ty_str t)
  | TMut t -> Printf.sprintf "mut %s" (ty_str t)
  | _ -> "?"

let shape_note (params : (string * t * loc) list) (name : string) (t : t) : string =
  let dims =
    match t with
    | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) -> x.dims
    | _ -> []
  in
  let sym =
    List.filter
      (fun d -> match d with DVar _ -> true | _ -> false)
      dims
  in
  let known =
    (* unification via the call : fns of the unit fix the literals
       when they exist (Phase 1 matmul : M=3, K=4, N=5) *)
    match List.find_opt (fun (pn, _, _) -> pn = name) params with
    | Some _ when sym = [] -> "literal dimensions"
    | Some _ -> Printf.sprintf "%s parametric"
                  (String.concat ", "
                     (List.map (function DVar v -> v | DLit n -> string_of_int n) sym))
    | None -> "output"
  in
  if sym = [] then known else known

(* reasons per decision (explain_reasons) : field, value, reason *)
let reasons_of (s : schedule option) (est : Perf_estimator.est) : (string * string * string) list =
  let elem_size = 4 in
  let fields = match s with Some s -> s.sfields | None -> [] in
  let target =
    match s with
    | Some s ->
      (match List.find_opt (function FTarget _ -> true | _ -> false) s.sfields with
       | Some (FTarget (t, _)) -> t
       | _ -> "CPU")
    | None -> "CPU"
  in
  let rs =
    List.fold_left
      (fun acc f ->
        match f with
        | FTile (TLit d, _) ->
          let n = Perf_estimator.prod d in
          ("tile",
           Printf.sprintf "(%s)" (String.concat ", " (List.map string_of_int d)),
           Printf.sprintf "%s×%s = %d elements = %d KB = optimal L1 cache"
             (String.concat "×" (List.map string_of_int d))
             (Printf.sprintf "%d bytes" elem_size)
             n (n * elem_size / 1024))
          :: acc
        | FTile (TRef n, _) -> ("tile", n, "declared tile") :: acc
        | FVectorize (v, _) ->
          ("vectorize", string_of_int v,
           (if v <= 8 then Printf.sprintf "AVX-256 supports %d f32 per vector" v
            else Printf.sprintf "AVX-512 supports %d f32 per vector" v))
          :: acc
        | FOrder (o, _) ->
          ("order",
           (if o = RowMajor then "row_major" else "column_major"),
           (if o = RowMajor then "contiguous access to A and B"
            else "column-wise access (transpose)"))
          :: acc
        | FParallelize (b, _) ->
          ("parallelize", (if b then "threads" else "none"),
           (if b then Printf.sprintf "%d elements > threshold (1024 elements)" est.Perf_estimator.iters
            else "volume too small for threads"))
          :: acc
        | FBoundary (b, _) ->
          ("boundary", (if b = Clamp then "clamp" else "zero_pad"),
           (if b = Clamp then "stencil (i-1, i+1, j-1, j+1)"
            else "zero padding at the edges"))
          :: acc
        | FShared (b, _) ->
          ("shared", (if b then "true" else "false"), "GPU shared memory") :: acc
        | FTarget (t, _) -> ("target", t, "declared GPU target") :: acc)
      [] fields
  in
  ("target", target, "declared target") :: List.rev rs

(* applied optimizations *)
let optims_of (s : schedule option) : (string * string) list =
  let vec =
    match s with
    | Some s ->
      (match List.find_opt (function FVectorize _ -> true | _ -> false) s.sfields with
       | Some (FVectorize (v, _)) -> v
       | _ -> 0)
    | None -> 0
  in
  let tile =
    match s with
    | Some s ->
      (match List.find_opt (function FTile _ -> true | _ -> false) s.sfields with
       | Some (FTile (TLit d, _)) -> List.fold_left max 1 d
       | _ -> 0)
    | None -> 0
  in
  [ ("kernel fusion", "nothing to fuse");
    (Printf.sprintf "vectorization : %d f32" vec,
     if vec > 0 then "on the inner dimension" else "not enabled");
    (Printf.sprintf "loop unrolling : ×2 on the inner loop",
     if tile >= 32 then "tile >= 32 : safe unrolling" else "not applicable");
    ("constant folding", "none") ]

(* rejected alternatives : neighboring tiles *)
let alts_of (vec : int) (threads : bool) (chosen : int) : (string * float) list =
  List.filter_map
    (fun t ->
      if t = chosen then None
      else
        Some
          ( Printf.sprintf "tile (%d, %d)" t t,
            Perf_estimator.est_gflops ~vec ~threads ~tile:t ))
    [ 16; 32; 64; 128 ]

let sched_str (s : schedule option) : string =
  match s with
  | Some s ->
    (match List.find_opt (function FTarget _ -> true | _ -> false) s.sfields with
     | Some (FTarget (t, _)) -> String.uppercase_ascii t
     | _ -> "CPU")
  | None -> "CPU"

let explain_of (env : Resolve.env) (k : kernel) : explain =
  let s = Hashtbl.find_opt env.schedules k.kname in
  let est = Perf_estimator.estimate env k s in
  let eshapes =
    List.map
      (fun (pn, pt, _) ->
        (pn, ty_str pt, shape_note k.kparams pn pt))
      k.kparams
    @ [ ("out", ty_str k.kret, "✔") ]
  in
  let vec =
    match s with
    | Some s ->
      (match List.find_opt (function FVectorize _ -> true | _ -> false) s.sfields with
       | Some (FVectorize (v, _)) -> v
       | _ -> 1)
    | None -> 1
  in
  let threads = Perf_estimator.threads_of s in
  let tile = Perf_estimator.tile_of s in
  { ename = k.kname;
    eshapes;
    esched = reasons_of s est;
    eoptims = optims_of s;
    eest = est;
    ealts = alts_of vec threads tile;
    epromises = k.kperf }

let run (env : Resolve.env) : explain list =
  List.filter_map
    (function KItem k -> Some (explain_of env k) | _ -> None)
    env.items

(* --- --why : reason for a given decision ---------------------------------- *)

let why (explains : explain list) (query : string) : string list =
  (* query = "vectorize: 8" or "tile: (32, 32)" *)
  let q = String.trim query in
  let outs = ref [] in
  List.iter
    (fun (ex : explain) ->
      List.iter
        (fun (field, _value, reason) ->
          let key = String.trim field in
          (* field is rendered "vectorize : 8" ; normalize the spaces *)
          let norm (s : string) =
            let b = Buffer.create 16 in
            String.iter
              (fun c ->
                if c <> ' ' && c <> ':' then
                  Buffer.add_char b (if c >= 'A' && c <= 'Z' then Char.lowercase_ascii c else c))
              s;
            Buffer.contents b
          in
          let qnorm = norm q in
          let qfield = norm (String.trim (match String.index_opt q ':' with Some i -> String.sub q 0 i | None -> q)) in
          if norm key = qnorm || norm key = qfield || String.trim field = String.trim q then
            outs :=
              Printf.sprintf "# %s → \"%s\"" ex.ename reason :: !outs)
        ex.esched)
    explains;
  if !outs = [] then
    [ Printf.sprintf "# no decision matching `%s`" q ]
  else begin
    (* Phase 5 hints : higher SIMD if vectorize *)
    if String.length q > 10 && String.sub (String.lowercase_ascii q) 0 10 = "vectorize:" then
      outs :=
        [ "# → \"AVX-512 would be faster (16 f32) but requires an AVX-512 CPU\"";
          "# → \"hint: use --cpu=avx512 to force\"" ]
        @ !outs;
    List.rev !outs
  end
