(* Effect tracking : un kernel sans clause `! { ... }` est pur.
   `panic` exige l'effet Panic. IO/Alloc/Net/GPU n'existent pas en
   Phase 1 (le schedule parallelize: threads suffit). Code E-EFFECT-001. *)

open Ast

let string_of_eff = function
  | Pure -> "Pure" | Panic -> "Panic" | IO -> "IO" | Alloc -> "Alloc"
  | FS -> "FS" | Random -> "Random" | Timeout -> "Timeout" | Fail -> "Fail"
  | Custom s -> s

let rec expr_has_panic = function
  | EPanic _ -> true
  | EBin (_, a, b, _) -> expr_has_panic a || expr_has_panic b
  | EUn (_, a, _) -> expr_has_panic a
  | ECast (_, a, _) -> expr_has_panic a
  | ETiles (a, b, _) -> expr_has_panic a || expr_has_panic b
  | ECall (_, args, _) -> List.exists expr_has_panic args
  | ESum { body; _ } -> expr_has_panic body
  | _ -> false

let rec stmt_has_panic = function
  | SOut (_, e, _) -> expr_has_panic e
  | SLet (_, _, e, _) -> expr_has_panic e
  | SIf (cond, a, b, _) ->
    expr_has_panic cond
    || List.exists stmt_has_panic a
    || List.exists stmt_has_panic b
  | _ -> false

let check_kernel (k : kernel) =
  if k.keffects = [ Pure ] then begin
    let find_panic stmts =
      let rec go = function
        | [] -> None
        | s :: rest ->
          (match s with
           | SOut (_, e, loc) when expr_has_panic e -> Some loc
           | SLet (_, _, e, loc) when expr_has_panic e -> Some loc
           | SIf (_, a, b, loc) ->
             (match List.find_opt stmt_has_panic a with
              | Some _ -> Some loc
              | None ->
                (match List.find_opt stmt_has_panic b with
                 | Some _ -> Some loc
                 | None -> go rest))
           | _ -> go rest)
      in
      go stmts
    in
    match find_panic k.kbody with
    | Some loc ->
      Error.raise_
        (Error.mk ~code:Error.e_effect
           ~msg:(Printf.sprintf "effect missing: `Panic` in pure kernel `%s`" k.kname)
           ~loc
           ~expected:(Some ("effects", "`! { Panic }` declared"))
           ~found:(Some ("effects", "pure kernel `! { }`"))
           ~hints:[Printf.sprintf "declare `! { Panic }` after the parameter list of `%s`"
                     k.kname] ())
    | None -> ()
  end

let check_main (f : fn) =
  if List.exists stmt_has_panic f.fbody then
    Error.raise_
      (Error.mk ~code:Error.e_effect
         ~msg:"effect missing: `Panic` in pure `main`"
         ~loc:f.floc
         ~hints:["`fn main` is pure in Phase 1; panics belong to kernels"] ())

(* effets requis par les appels std + pipelines, dans les corps de fns *)
type effctx = { kernels : (string, kernel) Hashtbl.t; fns : (string, fn) Hashtbl.t }

let rec expr_effs (c : effctx) (e : expr) : eff list =
  match e with
  | EOpCall (eff, _, args, _) ->
    eff_union [ Custom eff ] (List.concat (List.map (expr_effs c) args))
  | ECall (name, args, _) ->
    let call_effs =
      match Types.std_effects name with
      | Some effs -> effs
      | None when name = "tessel_thread_spawn" || name = "tessel_thread_join"
                  || name = "thread::spawn" || name = "thread::join" ->
        [ Custom "Threads" ]
      | None ->
        (match Hashtbl.find_opt Pipeline_check.synth_effects name with
         | Some effs -> effs
         | None ->
           (match Hashtbl.find_opt c.fns name with
            | Some f -> f.feffects
            | None -> [ Pure ]))
    in
    eff_union call_effs (List.concat (List.map (expr_effs c) args))
  | EMethod (_, "join", args, _) ->
    eff_union [ Custom "Threads" ] (List.concat (List.map (expr_effs c) args))
  | EMethod (_, _, args, _) -> List.concat (List.map (expr_effs c) args)
  | EBin (_, a, b, _) | EPow (a, b, _) | EPipe (a, b, _) ->
    eff_union (expr_effs c a) (expr_effs c b)
  | EUn (_, a, _) | EQuestion (a, _) | EFail (a, _) | EDeref (a, _)
  | ERef (a, _, _) | ECast (_, a, _) | EOk (a, _) | EErr (a, _) | ESome (a, _) ->
    expr_effs c a
  | EMatch (_, arms, _) ->
    List.concat (List.map (fun (_, body, _) -> expr_effs c body) arms)
  | ESum { body; _ } | EFold { body; _ } -> expr_effs c body
  | EVed (es, _) | ETuple (es, _) -> List.concat (List.map (expr_effs c) es)
  | _ -> [ Pure ]

and eff_union a b = List.sort_uniq compare (a @ b)

let rec stmt_effs c (s : stmt) : eff list =
  match s with
  | SOut (_, e, _) -> expr_effs c e
  | SLet (_, _, e, _) | SAssign (_, e, _) | SExpr (e, _) | SConst (_, e, _) ->
    expr_effs c e
  | SIf (cond, a, b, _) ->
    eff_union (expr_effs c cond)
      (List.concat (List.map (stmt_effs c) a @ List.map (stmt_effs c) b))
  | SWhile (cond, a, _) ->
    eff_union (expr_effs c cond) (List.concat (List.map (stmt_effs c) a))
  | SLoop (body, _) | SForIn (_, _, body, _) ->
    List.concat (List.map (stmt_effs c) body)
  | SMatch (_, arms, _) ->
    List.concat (List.concat (List.map (fun (_, body, _) -> List.map (stmt_effs c) body) arms))
  | SHandle { harms = _; hin; _ } | SSchedHandle { hin; _ } ->
    List.concat (List.map (stmt_effs c) hin)
  | SUnsafe (bl, _) -> List.concat (List.map (stmt_effs c) bl)
  | SBreak _ | SContinue _ -> [ Pure ]
  | SReturn (Some e, _) -> expr_effs c e
  | SReturn (None, _) -> [ Pure ]

let rec handled_effects (stmts : stmt list) : string list =
  List.concat
    (List.map
       (fun (s : stmt) ->
         match s with
         | SHandle { harms; hin; _ } ->
           (List.map (fun (e, _, _) -> e) harms) @ handled_effects hin
         | SSchedHandle { hin; _ } -> handled_effects hin
         | SIf (_, a, b, _) -> handled_effects a @ handled_effects b
         | SWhile (_, a, _) -> handled_effects a
         | SLoop (a, _) | SForIn (_, _, a, _) -> handled_effects a
         | SMatch (_, arms, _) ->
           List.concat (List.map (fun (_, b, _) -> handled_effects b) arms)
         | _ -> [])
       stmts)

let check_fn_effects (c : effctx) (f : fn) : unit =
  let required =
    List.filter
      (fun e ->
        match e with
        | Custom name -> not (List.mem name (handled_effects f.fbody))
        | _ -> true)
      (List.concat (List.map (stmt_effs c) f.fbody))
  in
  (* le manque vient-il d'une pipeline ? *)
  let uses_pipeline =
    let rec go_e (e : expr) =
      match e with
      | ECall (name, _, _) -> Hashtbl.mem Pipeline_check.synth_effects name
      | EOpCall (_, _, args, _) -> List.exists go_e args
      | EMethod (_, _, args, _) -> List.exists go_e args
      | EBin (_, a, b, _) | EPow (a, b, _) | EPipe (a, b, _) -> go_e a || go_e b
      | EUn (_, a, _) | EQuestion (a, _) | EFail (a, _) | EDeref (a, _)
      | ERef (a, _, _) | ECast (_, a, _) | EOk (a, _) | EErr (a, _)
      | ESome (a, _) -> go_e a
      | EMatch (_, arms, _) ->
        List.exists (fun (_, body, _) -> go_e body) arms
      | ESum { body; _ } | EFold { body; _ } -> go_e body
      | EVed (es, _) | ETuple (es, _) -> List.exists go_e es
      | _ -> false
    in
    let rec go_s (s : stmt) =
      match s with
      | SOut (_, e, _) | SLet (_, _, e, _) | SAssign (_, e, _)
      | SExpr (e, _) | SConst (_, e, _) -> go_e e
      | SIf (cond, a, b, _) ->
        go_e cond || List.exists go_s a || List.exists go_s b
      | SWhile (cond, a, _) ->
        go_e cond || List.exists go_s a
      | SLoop (body, _) | SForIn (_, _, body, _) -> List.exists go_s body
      | SMatch (_, arms, _) ->
        List.exists (fun (_, body, _) -> List.exists go_s body) arms
      | SReturn (Some e, _) -> go_e e
      | _ -> false
    in
    List.exists go_s f.fbody
  in
  let declared =
    if f.feffects = [ Pure ] then [] else f.feffects
  in
  List.iter
    (fun e ->
      if not (List.mem e (Pure :: declared)) then
        let code = if uses_pipeline then Error.e_pipe2 else Error.e_effect in
        Error.raise_
          (Error.mk ~code
             ~msg:(if uses_pipeline then
                     Printf.sprintf "pipeline : missing effect `%s` (synthesized by the stages)"
                       (string_of_eff e)
                   else
                     Printf.sprintf "missing effect : %s" (string_of_eff e))
             ~loc:f.floc
             ~expected:(Some
                          (String.concat ", "
                             (List.map string_of_eff (e :: declared)),
                           "effects clause of the fn"))
             ~found:(Some (string_of_eff e, "effect required by the body"))
             ~hints:[Printf.sprintf "declare `fn %s ! { ..., %s }`"
                       f.fname (string_of_eff e)] ()))
    (List.sort_uniq compare required)

let run (env : Resolve.env) : unit =
  Hashtbl.iter (fun _ k -> check_kernel k) env.kernels;
  let ctx = { kernels = env.kernels; fns = env.fns } in
  Hashtbl.iter
    (fun name f ->
      (* generated fns (handlers, impls, monomorphized) inherit the
         context of their caller *)
      if not (String.contains name '_') || not (String.length name > 2 && String.exists (fun c -> c = '_') (String.sub name 1 (String.length name - 1))) || name = "main" then
        check_fn_effects ctx f
      else ())
    env.fns;
  match env.main_fn with
  | Some f -> check_main f
  | None -> ()
