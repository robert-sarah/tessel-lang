(* Phase 5 R3 : schedules as first-class values.
   Evaluates schedule expressions (literals CPU { ... }, CPU.default(),
   combinators with_*, compose, fallback) into a schedule_record. *)

open Ast

type srec = {
  starget : string;                        (* cpu | gpu | vulkan | ... *)
  sfields : sched_field list;
  sfallback : srec option;                 (* fallback(s1, s2) : the 2nd as reserve *)
}

let default_of (n : string) : srec =
  { starget = String.lowercase_ascii n; sfields = []; sfallback = None }

(* value of a combinator argument as text (for explain) *)
let dummy : loc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 }

let rec value_str (e : expr) : string =
  match e with
  | ELit (LInt n, _) -> string_of_int n
  | ELit (LFloat f, _) -> Printf.sprintf "%.6g" f
  | ELit (LBool b, _) -> if b then "true" else "false"
  | EVar (v, _) -> v
  | ETuple (es, _) -> "(" ^ String.concat ", " (List.map value_str es) ^ ")"
  | EString (s, _) -> s
  | _ -> "<expr>"

let args_str (args : expr list) : string =
  String.concat ", " (List.map value_str args)

(* expr → schedule field ; None if the argument does not fit the combinator *)
let field_of (comb : string) (args : expr list) : sched_field option =
  match comb, args with
  | "with_tile", [ ETuple ([ ELit (LInt a, _); ELit (LInt b, _) ], _) ] ->
    Some (FTile (TLit [ a; b ], dummy))
  | "with_tile", [ ELit (LInt a, _); ELit (LInt b, _) ] -> Some (FTile (TLit [ a; b ], dummy))
  | "with_vectorize", [ ELit (LInt v, _) ] -> Some (FVectorize (v, dummy))
  | "with_parallelize", [ EVar ("threads", _) ] -> Some (FParallelize (true, dummy))
  | "with_parallelize", [ EVar ("none", _) ] -> Some (FParallelize (false, dummy))
  | "with_order", [ EVar ("row_major", _) ] -> Some (FOrder (RowMajor, dummy))
  | "with_order", [ EVar ("column_major", _) ] -> Some (FOrder (ColumnMajor, dummy))
  | "with_boundary", [ EVar ("clamp", _) ] -> Some (FBoundary (Clamp, dummy))
  | "with_boundary", [ EVar ("zero_pad", _) ] -> Some (FBoundary (ZeroPad, dummy))
  | "with_shared", [ ELit (LBool b, _) ] -> Some (FShared (b, dummy))
  | "with_target", [ EVar (t, _) ] -> Some (FTarget (t, dummy))
  | _ -> None

(* same for the fields of a literal CPU { tile: (32, 32), vectorize: 8 } *)
let lit_field_of (name : string) (e : expr) : sched_field option =
  field_of ("with_" ^ name) [ e ]

let add_field (fields : sched_field list) (f : sched_field) : sched_field list =
  (* the new field replaces the old one of the same kind *)
  let kind = function
    | FTile _ -> 0 | FOrder _ -> 1 | FVectorize _ -> 2 | FParallelize _ -> 3
    | FTarget _ -> 4 | FBoundary _ -> 5 | FShared _ -> 6
  in
  f :: List.filter (fun g -> kind g <> kind f) fields

let combine ~(base : srec) (over : srec) : srec =
  let fields = List.fold_left add_field base.sfields over.sfields in
  { starget = over.starget; sfields = fields; sfallback = base.sfallback }

let rec eval (env : (string, srec) Hashtbl.t) (e : expr) : srec option =
  match e with
  | ESched (n, fields, _) ->
    let fs =
      List.fold_left
        (fun acc (f, e) ->
          match lit_field_of f e with
          | Some sf -> add_field acc sf
          | None -> acc)
        [] fields
    in
    Some { starget = String.lowercase_ascii n; sfields = fs; sfallback = None }
  | ESchedDefault (n, _) -> Some (default_of n)
  | ESchedPipe (s, comb, args, _) ->
    (match eval env s with
     | Some base ->
       (match field_of comb args with
        | Some f -> Some { base with sfields = add_field base.sfields f }
        | None -> Some base)
     | None -> None)
  | ESchedComb ("compose", a, b, _) ->
    (match (eval env a, eval env b) with
     | Some sa, Some sb -> Some (combine ~base:sa sb)
     | _ -> None)
  | ESchedComb ("fallback", a, b, _) ->
    (match (eval env a, eval env b) with
     | Some sa, Some sb -> Some { sa with sfallback = Some sb }
     | _ -> None)
  | EVar (v, _) -> Hashtbl.find_opt env v
  | _ -> None

(* rendu texte type spec : CPU { tile: (32, 32), vectorize: 8 } *)
let to_string (s : srec) : string =
  let f = function
    | FTile (TLit d, _) ->
      Printf.sprintf "tile: (%s)" (String.concat ", " (List.map string_of_int d))
    | FTile (TRef n, _) -> Printf.sprintf "tile: %s" n
    | FVectorize (v, _) -> Printf.sprintf "vectorize: %d" v
    | FParallelize (true, _) -> "parallelize: threads"
    | FParallelize (false, _) -> "parallelize: none"
    | FOrder (RowMajor, _) -> "order: row_major"
    | FOrder (ColumnMajor, _) -> "order: column_major"
    | FBoundary (Clamp, _) -> "boundary: clamp"
    | FBoundary (ZeroPad, _) -> "boundary: zero_pad"
    | FShared (b, _) -> Printf.sprintf "shared: %b" b
    | FTarget (t, _) -> Printf.sprintf "target: %s" t
  in
  (* cibles CPU (dont aarch64 NEON 4xf32, wasm SIMD128) vs cibles GPU *)
  let target = String.uppercase_ascii
      (if s.starget = "cpu" || s.starget = "aarch64" || s.starget = "wasm"
       then "CPU" else "GPU") in
  (* canonical display order : parallelize, tile, vectorize, order,
     boundary, shared, target (order expected by the e2e and the spec) *)
  let rank = function
    | FParallelize _ -> 0
    | FTile _ -> 1
    | FVectorize _ -> 2
    | FOrder _ -> 3
    | FBoundary _ -> 4
    | FShared _ -> 5
    | FTarget _ -> 6
  in
  let fields = List.stable_sort (fun a b -> compare (rank a) (rank b)) s.sfields in
  if fields = [] then Printf.sprintf "%s { }" target
  else Printf.sprintf "%s { %s }" target (String.concat ", " (List.map f fields))

(* --schedule-file : lignes "key: value" → champs schedule *)
let fields_of_strings (ls : (string * string) list) : sched_field list =
  List.filter_map
    (fun (k, v) ->
      match k with
      | "tile" ->
        (* "(64, 64)" ou "64" *)
        let nums =
          String.split_on_char ',' v
          |> List.map (fun s ->
              let b = Buffer.create 8 in
              String.iter (fun c -> if c >= '0' && c <= '9' then Buffer.add_char b c) s;
              Buffer.contents b)
          |> List.filter_map (fun s ->
              try Some (int_of_string s) with _ -> None)
        in
        if nums = [] then None else Some (FTile (TLit nums, dummy))
      | "vectorize" ->
        (try Some (FVectorize (int_of_string v, dummy)) with _ -> None)
      | "parallelize" ->
        Some (FParallelize (String.lowercase_ascii v = "threads", dummy))
      | "order" ->
        if String.lowercase_ascii v = "column_major" then Some (FOrder (ColumnMajor, dummy))
        else Some (FOrder (RowMajor, dummy))
      | "boundary" ->
        if String.lowercase_ascii v = "zero_pad" then Some (FBoundary (ZeroPad, dummy))
        else Some (FBoundary (Clamp, dummy))
      | "shared" -> Some (FShared (String.lowercase_ascii v = "true", dummy))
      | "target" -> Some (FTarget (String.lowercase_ascii v, dummy))
      | _ -> None)
    ls
