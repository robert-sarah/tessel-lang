(* Match exhaustiveness Phase 2 (E-MATCH-001) :
   a `_` arm or a bare binding covers everything ; otherwise, the seen
   constructors must cover the whole set : Ok+Err for Result, Some+None for
   Option ; literals without _ are considered incomplete. *)

open Ast

let heads_of (arms : (pattern * 'a * loc) list) : string list * bool =
  let heads = ref [] and catch_all = ref false in
  List.iter
    (fun (p, _, _) ->
      let rec go = function
        | PWild _ -> catch_all := true
        | PBind _ -> catch_all := true
        | PUnit _ -> ()
        | PLit _ -> catch_all := true (* simplification Phase 2 *)
        | PNone _ -> heads := "None" :: !heads
        | PSome (_, _) -> heads := "Some" :: !heads
        | POk (_, _) -> heads := "Ok" :: !heads
        | PErr (_, _) -> heads := "Err" :: !heads
        | PTuple (ps, _) -> List.iter go ps
      in
      go p)
    arms;
  (!heads, !catch_all)

let rec walk_expr (loc_of : unit -> unit) (e : expr) : unit =
  match e with
  | EMatch (_, arms, loc) ->
    let heads, catch_all = heads_of arms in
    if not catch_all then begin
      let has x = List.mem x heads in
      if (has "Ok" && not (has "Err")) || (has "Err" && not (has "Ok")) then
        let missing = if has "Ok" then "Err(_)" else "Ok(_)" in
        Error.raise_
          (Error.mk ~code:Error.e_match
             ~msg:"non-exhaustive match"
             ~loc
             ~expected:(Some (missing, "missing pattern"))
             ~found:(Some (String.concat ", " heads, "covered patterns"))
             ~hints:[Printf.sprintf "add an arm `%s => ...` or `_ => ...`"
                       (if has "Ok" then "Err(e)" else "Ok(v)")] ())
      else if (has "Some" && not (has "None")) || (has "None" && not (has "Some")) then
        let missing = if has "Some" then "None" else "Some(_)" in
        Error.raise_
          (Error.mk ~code:Error.e_match
             ~msg:"non-exhaustive match"
             ~loc
             ~expected:(Some (missing, "missing pattern"))
             ~found:(Some (String.concat ", " heads, "covered patterns"))
             ~hints:[Printf.sprintf "add an arm `%s` or `_ => ...`"
                       (if has "Some" then "None" else "Some(v)")] ())
    end;
    List.iter (fun (p, body, _) -> ignore p; walk_expr loc_of body) arms
  | EMethod (_, _, args, _) -> List.iter (walk_expr loc_of) args
  | EBin (_, a, b, _) | EPow (a, b, _) | EPipe (a, b, _) ->
    walk_expr loc_of a; walk_expr loc_of b
  | EUn (_, a, _) | EQuestion (a, _) | EFail (a, _) | EDeref (a, _)
  | ERef (a, _, _) | ECast (_, a, _) | EOk (a, _) | EErr (a, _) | ESome (a, _) ->
    walk_expr loc_of a
  | ESum { body; _ } -> walk_expr loc_of body
  | EFold { body; _ } -> walk_expr loc_of body
  | EVed (es, _) | ETuple (es, _) -> List.iter (walk_expr loc_of) es
  | _ -> ()

let rec walk_stmt (e : expr -> unit) (s : stmt) : unit =
  match s with
  | SOut (_, x, _) -> e x
  | SLet (_, _, x, _) | SAssign (_, x, _) | SExpr (x, _) | SConst (_, x, _) -> e x
  | SIf (c, a, b, _) -> e c; List.iter (walk_stmt e) a; List.iter (walk_stmt e) b
  | SWhile (c, a, _) ->
    e c; List.iter (walk_stmt e) a
  | SLoop (a, _) | SForIn (_, _, a, _) -> List.iter (walk_stmt e) a
  | SHandle { hin; _ } | SSchedHandle { hin; _ } -> List.iter (walk_stmt e) hin
  | SMatch (scrut, arms, _) ->
    e scrut;
    List.iter (fun (p, body, _) -> ignore p; List.iter (walk_stmt e) body) arms
  | SUnsafe (bl, _) -> List.iter (walk_stmt e) bl
  | SBreak _ | SContinue _ -> ()
  | SReturn (Some x, _) -> e x
  | SReturn (None, _) -> ()

let run (env : Resolve.env) : unit =
  let check_fn (f : fn) =
    List.iter
      (walk_stmt (fun e -> walk_expr (fun () -> ()) e))
      f.fbody
  in
  Hashtbl.iter (fun _ f -> check_fn f) env.fns
