(* Schedule validation : CPU target only, positive tiles of
   rank ≤ the kernel, vectorize ∈ {4, 8, 16}, boundary mandatory for
   stencil kernels (accesses with ± offset). Code E-SCHED-001. *)

open Ast

let stencil_kernel (k : kernel) : bool =
  let idx_has_offset = function
    | IBin _ -> true
    | IVar _ | ILit _ -> false
  in
  let rec expr_stencil = function
    | EIndex (_, idxs, _) -> List.exists idx_has_offset idxs
    | EBin (_, a, b, _) -> expr_stencil a || expr_stencil b
    | EUn (_, a, _) -> expr_stencil a
    | ECast (_, a, _) -> expr_stencil a
    | ETiles (a, b, _) -> expr_stencil a || expr_stencil b
    | ECall (_, args, _) -> List.exists expr_stencil args
    | ESum { body; _ } -> expr_stencil body
    | _ -> false
  in
  let rec stmt_stencil = function
    | SOut (_, e, _) -> expr_stencil e
    | SLet (_, _, e, _) -> expr_stencil e
    | SIf (_, a, b, _) ->
      List.exists stmt_stencil a || List.exists stmt_stencil b
    | _ -> false
  in
  List.exists stmt_stencil k.kbody

let rank_of (t : t) : int =
  match t with
  | TTensor { dims; _ } | TBorrow (TTensor { dims; _ }) | TOwned (TTensor { dims; _ }) ->
    List.length dims
  | _ -> 0

let check_schedule (env : Resolve.env) (s : schedule) : unit =
  match Hashtbl.find_opt env.kernels s.sname with
  | None -> () (* already checked by resolve *)
  | Some k ->
    let err ~msg ?(expected : (string * string) option = None)
        ?(found : (string * string) option = None) ?(hints = []) loc =
      Error.raise_
        (Error.mk ~code:Error.e_sched ~msg ~loc ~expected ~found ~hints ())
    in
    let rank = rank_of k.kret in
    List.iter
      (fun f ->
        match f with
        | FTarget ("vulkan", _) | FTarget ("cuda", _)
        | FTarget ("metal", _) | FTarget ("apple", _) -> ()
        | FTarget (t, loc) ->
          if t <> "CPU" then
            err ~msg:(Printf.sprintf "unknown target `%s` in Phase 1" t) loc
              ~expected:(Some ("CPU", "valid Phase 1 target"))
              ~found:(Some (t, "declared target"))
              ~hints:["valid target in Phase 1: `CPU`"]
        | FTile (tv, loc) ->
          let dims =
            match tv with
            | TLit d -> d
            | TRef name ->
              (match Hashtbl.find_opt env.tiles name with
               | Some t -> t.tdims
               | None ->
                 err ~msg:(Printf.sprintf "unknown tile `%s`" name) loc
                   ~hints:[Printf.sprintf "declare it with `tile %s = (32, 32)`" name])
          in
          if dims = [] then
            err ~msg:"empty tile" loc ~hints:["a tile has one or two dimensions"];
          List.iter
            (fun d ->
              if d <= 0 then
                err ~msg:(Printf.sprintf "invalid tile size %d" d) loc
                  ~expected:(Some ("tile size > 0", "tile dimension"))
                  ~found:(Some (string_of_int d, "declared tile"))
                  ~hints:["tile sizes are positive integers"])
            dims;
          if List.length dims > rank then
            err ~msg:(Printf.sprintf "tile rank %d exceeds kernel rank %d"
                        (List.length dims) rank)
              loc
              ~expected:(Some (Printf.sprintf "rank ≤ %d" rank, (Printf.sprintf "kernel `%s`" k.kname)))
              ~found:(Some (Printf.sprintf "rank %d" (List.length dims), "declared tile"))
              ~hints:[Printf.sprintf "kernel `%s` returns a rank-%d tensor"
                        k.kname rank]
        | FVectorize (v, loc) ->
          if v <> 4 && v <> 8 && v <> 16 then
            err ~msg:(Printf.sprintf "invalid vectorize %d" v) loc
              ~expected:(Some ("4, 8 or 16", "vectorize width"))
              ~found:(Some (string_of_int v, "declared width"))
              ~hints:["vectorize accepts 4, 8 or 16 lanes in Phase 1"]
        | FParallelize (_, _) -> ()   (* threads | none : valide par grammaire *)
        | FOrder (_, _) -> ()         (* row_major | column_major : idem *)
        | FBoundary (_, _) -> ()
        | FShared (_, _) -> ())
      s.sfields;
    (* boundary mandatory for stencils *)
    let has_boundary =
      List.exists (function FBoundary _ -> true | _ -> false) s.sfields in
    if stencil_kernel k && not has_boundary then
      Error.raise_
        (Error.mk ~code:Error.e_sched
           ~msg:(Printf.sprintf "missing boundary for stencil kernel `%s`" s.sname)
           ~loc:s.sloc
           ~expected:(Some ("boundary", "clamp or zero_pad"))
           ~found:(Some ("boundary", "absent"))
           ~hints:["add `boundary: clamp` or `boundary: zero_pad` to the schedule"] ())

let run (env : Resolve.env) : unit =
  Hashtbl.iter (fun _ s -> check_schedule env s) env.schedules
