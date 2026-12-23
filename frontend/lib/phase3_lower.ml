(* Lowering Phase 3 : desugaring into .tir v0.3
   - effect handlers -> fns Effect__op (pre-collected) ; EOpCall -> call
   - traits -> static dispatch Type__method ; monomorphization of generic
     fns per call site
   - fields -> typed EGetField ; modules -> mangled names *)

open Ast

type ctx = {
  env : Resolve.env;
  mono_done : (string, unit) Hashtbl.t;
  registered : (string, unit) Hashtbl.t;
}

(* --- async/await (Phase 5) ------------------------------------------------
   async fn : accepted syntax, compiled like an ordinary fn (the parser
   registers async names via register_async). A wrapper fn
   __async_task_<f> (same params, body = call of f) is emitted in the
   tir : task-registry entry for a future cooperative scheduler
   backend (tessel_async_spawn/join_all/yield do not exist yet).
   `await e` is desugared by the parser into `__tessel_await(e)` then
   rewritten here into a direct call (cooperative emulation). *)
let async_fns : (string, unit) Hashtbl.t = Ast.async_fns

let register_async (name : string) : unit = Hashtbl.replace async_fns name ()

let is_async (name : string) : bool = Hashtbl.mem async_fns name

(* E-ASYNC-003 : await outside an async fn (code planned by the Phase 5 spec ;
   error.ml does not define it yet → code emitted as a literal *)
let e_async3 = "E-ASYNC-003"

(* does the fn exist (fns table or items, for mangled imports) ? *)
let has_fn c n =
  Hashtbl.mem c.env.Resolve.fns n
  || List.exists
       (function FItem { fname = n2; _ } -> n2 = n | _ -> false)
       c.env.items

let is_std_prefix n =
  List.mem n
    [ "String"; "io"; "fs"; "math"; "time"; "std"; "tensor"; "collections";
      "str"; "http"; "net"; "json"; "random"; "app"; "canvas"; "thread";
      "async"; "Async"; "Mutex"; "BTreeMap"; "canvas2" ]

let rec ty_name (t : t) : string =
  match t with
  | TNamed s -> s
  | TBorrow u | TOwned u | TMut u -> ty_name u
  | _ -> "?" 
(* light inference : type of an expression in a var env -> t *)
let rec infer (c : ctx) (env : (string * t) list) (e : expr) : t =
  match e with
  | EVar (x, _) -> (match List.assoc_opt x env with Some t -> t | None -> TNamed "?")
  | EStructLit (n, _, _) -> TNamed n
  | ERef (a, _, _) -> (match infer c env a with TUnit -> TNamed "?" | t -> t)
  | EGetField (tn, f, _, _) ->
    (match Hashtbl.find_opt c.env.structs tn with
     | Some st ->
       (match List.find_opt (fun sf -> sf.sfname = f) st.sfields with
        | Some sf -> sf.sfty
        | None -> TNamed "?")
     | None -> TNamed "?")
  | ECall (name, _, _) ->
    (match Hashtbl.find_opt c.env.fns name with
     | Some f -> (match f.fret with Some t -> t | None -> TUnit)
     | None -> TNamed "?")
  | EMethod (recv, m, _, _) ->
    let tn = ty_name (infer c env recv) in
    (match Hashtbl.find_opt c.env.method_map (tn, m) with
     | Some (mangled, _) ->
       (match Hashtbl.find_opt c.env.fns mangled with
        | Some f -> (match f.fret with Some t -> t | None -> TUnit)
        | None -> TNamed "?")
     | None ->
       (match Hashtbl.find_opt c.env.fns (tn ^ "__" ^ m) with
        | Some f -> (match f.fret with Some t -> t | None -> TUnit)
        | None -> TNamed "?"))
  | ECast (t, _, _) -> t
  | EBin (_, a, _, _) -> infer c env a
  | EString _ -> TString
  | ELit (LInt _, _) -> TScalar I32
  | ELit (LFloat _, _) -> TScalar F64
  | ELit (LBool _, _) -> TScalar Bool
  | EOk (a, _) -> TResult (infer c env a, TString)
  | EErr (a, _) -> TResult (TString, infer c env a)
  | ESome (a, _) -> TOption (infer c env a)
  | _ -> TNamed "?"

(* rewriting of an expression *)
let rec rw_expr c env (e : expr) : expr =
  match e with
  | EOpCall (eff, op, args, loc) ->
    let args = List.map (rw_expr c env) args in
    let mangled = eff ^ "__" ^ op in
    if Sys.getenv_opt "TESSEL_DEBUG" <> None then
      Printf.eprintf "[lower] EOpCall %s::%s -> %s : %b\n" eff op mangled
        (Hashtbl.mem c.env.fns mangled);
    if Hashtbl.mem c.env.fns mangled then ECall (mangled, args, loc)
    else EOpCall (eff, op, args, loc)   (* left for E-EFFECT-002 *)
  | ECall (("thread::spawn"), [ EClosure (ECall (fn, fnargs, _), _) ], loc) ->
    (* Phase 4 : thread::spawn(|| f(args)) -> tessel_thread_spawn f args *)
    ECall ("tessel_thread_spawn",
           (EVar (fn, loc) :: List.map (rw_expr c env) fnargs),
           loc)
  | ECall (("thread::join"), [ h ], loc) ->
    ECall ("tessel_thread_join", [ rw_expr c env h ], loc)
  | EMethod (r, ("join"), [], loc) ->
    ECall ("tessel_thread_join", [ rw_expr c env r ], loc)
  | ECall (("panic"), [ msg ], loc) ->
    ECall ("tessel_panic", [ rw_expr c env msg ], loc)
  | ECall ("__tessel_await", [ ECall (f, fargs, l2) ], loc)
    when Hashtbl.mem async_fns f ->
    (* real lowering : spawn of a ucontext coroutine (64 KB stack,
       direct resumption towards the caller) + blocking wait until the
       end of the task ; the backend generates the void(i64) thunk. *)
    ECall
      ( "Async::spawn_await",
        [ ECall (f, List.map (rw_expr c env) fargs, l2) ],
        loc )
  | ECall ("__tessel_await", [ e ], _loc) ->
    (* await of an already-computed value : returned as-is *)
    rw_expr c env e
  | EStringify (ex, loc) -> EStringify (ex, loc)
  | ECall (name, args, loc) ->
    let args = List.map (rw_expr c env) args in
    (match Hashtbl.find_opt c.env.aliases name with
     | Some full ->
       let bare =
         match String.rindex_opt full ':' with
         | Some i when i > 0 && full.[i - 1] = ':' ->
           (* rindex returns the LAST ':' of "m::f" (index of the 2nd) :
              the name starts at i+1. (historical bug i+2 → "dd" for
              math::add, truncated 2 characters too many) *)
           String.sub full (i + 1) (String.length full - i - 1)
         | _ -> full in
       ECall (bare, args, loc)
     | None ->
       (match String.split_on_char ':' name with
        | [ m; fn_ ] ->
          if not (is_std_prefix m) then begin
            let mangled = m ^ "__" ^ fn_ in
            if Hashtbl.mem c.env.fns mangled then ECall (mangled, args, loc)
            else ECall (name, args, loc)
          end
          else if has_fn c fn_ && not (Hashtbl.mem c.env.fns name) then
            (* imported fn : math::compute -> compute *)
            ECall (fn_, args, loc)
          else
            (match Hashtbl.find_opt c.env.fns name with
             | Some f when f.fgenerics <> [] ->
               let inst = mono_name c env f args in
               ECall (inst, args, loc)
             | _ -> ECall (name, args, loc))
        | _ ->
          (match Hashtbl.find_opt c.env.fns name with
           | Some f when f.fgenerics <> [] ->
             let inst = mono_name c env f args in
             ECall (inst, args, loc)
           | _ -> ECall (name, args, loc))))
  | EMethod (recv, m, args, loc) ->
    let recv' = rw_expr c env recv in
    let args' = List.map (rw_expr c env) args in
    let tn = ty_name (infer c env recv') in
    (match Hashtbl.find_opt c.env.method_map (tn, m) with
     | Some (mangled, _) -> ECall (mangled, recv' :: args', loc)
     | None ->
       (match Hashtbl.find_opt c.env.fns (tn ^ "__" ^ m) with
        | Some _ -> ECall (tn ^ "__" ^ m, recv' :: args', loc)
        | None -> EMethod (recv', m, args', loc)))
  | EField (recv, f, loc) ->
    let recv' = rw_expr c env recv in
    let tn = ty_name (infer c env recv') in
    if Hashtbl.mem c.env.structs tn then EGetField (tn, f, recv', loc)
    else EField (recv', f, loc)
  | EGetField (t, f, recv, loc) -> EGetField (t, f, rw_expr c env recv, loc)
  | EStructLit (n, fields, loc) ->
    EStructLit (n, List.map (fun (f, e) -> (f, rw_expr c env e)) fields, loc)
  | ESched (n, fields, loc) ->
    ESched (n, List.map (fun (f, e) -> (f, rw_expr c env e)) fields, loc)
  | EBin (op, a, b, l) -> EBin (op, rw_expr c env a, rw_expr c env b, l)
  | EPow (a, b, l) -> EPow (rw_expr c env a, rw_expr c env b, l)
  | EPipe (a, b, l) -> EPipe (rw_expr c env a, rw_expr c env b, l)
  | EUn (u, a, l) -> EUn (u, rw_expr c env a, l)
  | ECast (t, a, l) -> ECast (t, rw_expr c env a, l)
  | ERef (a, m, l) -> ERef (rw_expr c env a, m, l)
  | EDeref (a, l) -> EDeref (rw_expr c env a, l)
  | EQuestion (a, l) -> EQuestion (rw_expr c env a, l)
  | EFail (a, l) -> EFail (rw_expr c env a, l)
  | EOk (a, l) -> EOk (rw_expr c env a, l)
  | EErr (a, l) -> EErr (rw_expr c env a, l)
  | ESome (a, l) -> ESome (rw_expr c env a, l)
  | EVed (es, l) -> EVed (List.map (rw_expr c env) es, l)
  | ETuple (es, l) -> ETuple (List.map (rw_expr c env) es, l)
  | ESum { body; var; lo; hi; eloc } ->
    ESum { body = rw_expr c env body; var; lo = rw_expr c env lo;
           hi = rw_expr c env hi; eloc }
  | EFold { body; var; lo; hi; init; op; eloc } ->
    EFold { body = rw_expr c env body; var; lo = rw_expr c env lo;
            hi = rw_expr c env hi; init = rw_expr c env init; op; eloc }
  | EMatch (scrut, arms, l) ->
    EMatch (rw_expr c env scrut,
            List.map (fun (p, b, ll) -> (p, rw_expr c env b, ll)) arms, l)
  | other -> other

(* monomorphization : specialized copy added to the items *)
and mono_name c env (f : fn) (args : expr list) : string =
  let concrete =
    List.filter_map
      (fun (a : expr) ->
        match a with
        | ERef (inner, _, _) ->
          (match infer c env inner with
           | TNamed "?" -> None
           | t -> Some (ty_name t))
        | _ ->
          (match infer c env a with
           | TNamed "?" -> None
           | t -> Some (ty_name t)))
      args
  in
  let suffix = String.concat "_" concrete in
  let inst = f.fname ^ "__" ^ suffix in
  (* empty suffix = unknown type of the generic parameter at the call-site :
     we leave the call as-is rather than emitting a mangled name
     `f__` without a suffix (panic "unknown fn at codegen") *)
  if suffix = "" then f.fname
  else if Hashtbl.mem c.mono_done inst then inst
  else begin
    Hashtbl.replace c.mono_done inst ();
    let sub = List.combine (List.map fst f.fgenerics) concrete in
    let rec sub_ty (t : t) =
      match t with
      | TNamed s ->
        (match List.assoc_opt s sub with Some u -> TNamed u | None -> t)
      | TBorrow u -> TBorrow (sub_ty u)
      | TOwned u -> TOwned (sub_ty u)
      | TMut u -> TMut (sub_ty u)
      | _ -> t
    in
    let fparams = List.map (fun (n, t, m, l) -> (n, sub_ty t, m, l)) f.fparams in
    let env0 = List.map (fun (n, t, _, _) -> (n, t)) fparams in
    let specialized =
      { f with fname = inst; fparams; fbody = rw_stmts c env0 f.fbody;
               fgenerics = [] }
    in
    c.env.items <- FItem specialized :: c.env.items;
    inst
  end

and rw_stmts c env (stmts : stmt list) : stmt list =
  match stmts with
  | [] -> []
  | s :: rest ->
    let s' = rw_stmt c env s in
    let env' =
      match s with
      | SLet (x, _, e, _) ->
        let t = infer c env (rw_expr c env e) in
        env @ [ (x, t) ]
      | _ -> env
    in
    s' :: rw_stmts c env' rest

and rw_stmt c env (s : stmt) : stmt =
  match s with
  | SLet (x, m, e, l) -> SLet (x, m, rw_expr c env e, l)
  | SAssign (x, e, l) -> SAssign (x, rw_expr c env e, l)
  | SExpr (e, l) -> SExpr (rw_expr c env e, l)
  | SConst (x, e, l) -> SConst (x, rw_expr c env e, l)
  | SIf (cond, a, b, l) ->
    SIf (rw_expr c env cond, rw_stmts c env a, rw_stmts c env b, l)
  | SWhile (cond, body, l) ->
    SWhile (rw_expr c env cond, rw_stmts c env body, l)
  | SLoop (body, l) -> SLoop (rw_stmts c env body, l)
  | SForIn (x, col, body, l) ->
    let col' = rw_expr c env col in
    let elem =
      match infer c env col' with
      | TVec u -> u
      | _ -> TNamed "?" in
    SForIn (x, col', rw_stmts c (env @ [ (x, elem) ]) body, l)
  | SMatch (scrut, arms, l) ->
    SMatch (rw_expr c env scrut,
            List.map (fun (p, b, ll) ->
                let binds =
                  match p with
                  | PBind (x, _) -> [ (x, infer c env scrut) ]
                  | POk (PBind (x, _), _) ->
                    (match infer c env scrut with
                     | TResult (t, _) -> [ (x, t) ]
                     | _ -> [])
                  | PErr (PBind (x, _), _) ->
                    (match infer c env scrut with
                     | TResult (_, e2) -> [ (x, e2) ]
                     | _ -> [])
                  | PSome (PBind (x, _), _) ->
                    (match infer c env scrut with
                     | TOption t -> [ (x, t) ]
                     | _ -> [])
                  | _ -> []
                in
                (p, rw_stmts c (env @ binds) b, ll))
              arms, l)
  | SReturn (Some e, l) -> SReturn (Some (rw_expr c env e), l)
  | SHandle { harms; hin; hloc } ->
    SHandle { harms; hin = rw_stmts c env hin; hloc }
  | SSchedHandle { hscrut; hsched; hin; hloc } ->
    SSchedHandle { hscrut = rw_expr c env hscrut; hsched = rw_expr c env hsched;
                   hin = rw_stmts c env hin; hloc }
  | other -> other

(* pre-collection : SHandle -> fns Effect__op (resume/abort -> return) *)
let collect_handlers (env : Resolve.env) (items : item list) : item list =
  let rec go_stmt (s : stmt) : unit =
    match s with
    | SHandle { harms; _ } ->
      List.iter
        (fun (eff, _params, body) ->
          match Hashtbl.find_opt env.effects eff with
          | Some eff_decl ->
            List.iter
              (fun (op : effect_op) ->
                let mangled = eff ^ "__" ^ op.eoname in
                if not (Hashtbl.mem env.fns mangled) then begin
                  let hparams =
                    List.map (fun (n, t) -> (n, t, false, op.eoloc)) op.eoparams in
                  let body' =
                    let rec hb (s : stmt) : stmt =
                      match s with
                      | SExpr (ECall (("resume" | "abort"), [ v ], _), l) ->
                        SReturn (Some v, l)
                      | SIf (cond, a, b, l) ->
                        SIf (cond, List.map hb a, List.map hb b, l)
                      | SWhile (cond, bl, l) -> SWhile (cond, List.map hb bl, l)
                      | SLoop (bl, l) -> SLoop (List.map hb bl, l)
                      | SMatch (scrut, arms, l) ->
                        SMatch (scrut,
                                List.map (fun (p, bl, ll) -> (p, List.map hb bl, ll)) arms,
                                l)
                      | SHandle { harms; hin; hloc } ->
                        SHandle { harms; hin = List.map hb hin; hloc }
                      | SUnsafe (bl, l) -> SUnsafe (List.map hb bl, l)
                      | other -> other
                    in
                    List.map hb body
                  in
                  let hf =
                    { fname = mangled; fparams = hparams; fret = Some op.eoret;
                      feffects = [ Pure ]; fbody = body'; fpub = false;
                      fcomptime = false; fgenerics = []; floc = op.eoloc }
                  in
                  Hashtbl.replace env.fns mangled hf;
                  env.items <- FItem hf :: env.items
                end)
              eff_decl.efops
          | None -> ())
        harms
    | SIf (_, a, b, _) -> List.iter go_stmt a; List.iter go_stmt b
    | SWhile (_, a, _) -> List.iter go_stmt a
    | SLoop (a, _) | SForIn (_, _, a, _) -> List.iter go_stmt a
    | SMatch (_, arms, _) ->
      List.iter (fun (_, b, _) -> List.iter go_stmt b) arms
    | _ -> ()
  in
  let go_item (it : item) =
    match it with
    | FItem f -> List.iter go_stmt f.fbody
    | _ -> ()
  in
  List.iter go_item items;
  items

(* main pass *)
(* types of the structlit lets (static dispatch of traits) *)
let collect_slet_types (sts : stmt list) : (string * t) list =
  let rec go (acc : (string * t) list) (sts : stmt list) : (string * t) list =
    List.fold_left
      (fun acc s ->
        match s with
        | SLet (x, _, EStructLit (n, _, _), _) -> (x, TNamed n) :: acc
        | SIf (_, a, b, _) -> go (go acc a) b
        | SWhile (_, bl, _) -> go acc bl
        | SLoop (bl, _) -> go acc bl
        | SUnsafe (bl, _) -> go acc bl
        | _ -> acc)
      acc sts
  in
  go [] sts

let run (env : Resolve.env) : unit =
  (* E-ASYNC-003 : `await e` (__tessel_await) dans une fn non-async *)
  List.iter
    (function
      | FItem f when not (is_async f.fname) ->
        let rec has_await e =
          match e with
          | ECall ("__tessel_await", _, _) -> true
          | EBin (_, a, b, _) -> has_await a || has_await b
          | EUn (_, a, _) -> has_await a
          | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.exists has_await args
          | EMethod (r, _, args, _) -> has_await r || List.exists has_await args
          | ESum { body; _ } -> has_await body
          | ESchedPipe (s, _, args, _) -> has_await s || List.exists has_await args
          | ESchedComb (_, a, b, _) -> has_await a || has_await b
          | _ -> false
        in
        let rec go s =
          match s with
          | SOut (_, e, _) | SExpr (e, _) -> has_await e
          | SLet (_, _, e, _) | SAssign (_, e, _) -> has_await e
          | SIf (c, a, b, _) ->
            has_await c || List.exists go a || List.exists go b
          | SWhile (c, bl, _) -> has_await c || List.exists go bl
          | SLoop (bl, _) -> List.exists go bl
          | SForIn (_, col, bl, _) -> has_await col || List.exists go bl
          | SMatch (scrut, arms, _) ->
            has_await scrut
            || List.exists (fun (_, bl, _) -> List.exists go bl) arms
          | SHandle { hin; _ } | SSchedHandle { hin; _ } -> List.exists go hin
          | SUnsafe (bl, _) -> List.exists go bl
          | SReturn (Some e, _) -> has_await e
          | _ -> false
        in
        if List.exists go f.fbody then
          Error.raise_
            (Error.mk ~code:e_async3
               ~msg:(Printf.sprintf
                       "`await` outside an asynchronous context : `%s` is not declared `async fn`"
                       f.fname)
               ~loc:f.floc
               ~hints:[Printf.sprintf "declare the fn with `async fn %s` or remove the await" f.fname;
                       "`await expr` is only valid inside an `async fn`"] ())
      | _ -> ())
    env.items;
  (* async desugaring : wrapper fn = task-registry entry in the
     tir (shape : fn __async_task_<f>(params of f) { f(args...) }) *)
  let wrap_done = Hashtbl.create 8 in
  List.iter
    (function
      | FItem f when is_async f.fname && not (Hashtbl.mem wrap_done f.fname) ->
        Hashtbl.replace wrap_done f.fname ();
        let wname = "__async_task_" ^ f.fname in
        if not (Hashtbl.mem env.fns wname) then begin
          let args = List.map (fun (n, _, _, _) -> EVar (n, f.floc)) f.fparams in
          let wf =
            { fname = wname; fparams = f.fparams; fret = None;
              feffects = f.feffects;
              fbody = [ SExpr (ECall (f.fname, args, f.floc), f.floc) ];
              fpub = false; fcomptime = false; fgenerics = []; floc = f.floc }
          in
          Hashtbl.replace env.fns wname wf;
          env.items <- FItem wf :: env.items
        end
      | _ -> ())
    env.items;
  let c = { env; mono_done = Hashtbl.create 8; registered = Hashtbl.create 8 } in
  ignore (collect_handlers env env.items);
  (* monomorphized copies are added to env.items DURING the
     rewriting (mono_name) : we preserve these additions instead of overwriting *)
  let original = env.items in
  let rewritten =
    List.map
      (function
        | FItem f ->
          let env0 =
            List.map (fun (n, t, _, _) -> (n, t)) f.fparams
            @ collect_slet_types f.fbody
          in
          FItem { f with fbody = rw_stmts c env0 f.fbody }
        | other -> other)
      original
  in
  let added =
    List.filter
      (fun it ->
        match it with
        | FItem { fname; _ } ->
          not (List.exists
                 (function
                   | FItem { fname = n2; _ } -> n2 = fname
                   | _ -> false)
                 original)
        | _ -> false)
      env.items
  in
  (* fns must precede main (backend compilation order) *)
  let split_main lst =
    List.partition (function FItem { fname = "main"; _ } -> false | _ -> true) lst
  in
  let (a_fns, a_mains) = split_main added in
  let (r_fns, r_mains) = split_main rewritten in
  (* last expr of a fn with a non-unit return -> explicit return *)
  let add_implicit_returns (it : item) : item =
    match it with
    | FItem f ->
      (match f.fret, List.rev f.fbody with
       | Some (TUnit), _ | None, _ -> it
       | Some _, SExpr (e, l) :: rev_tl ->
         FItem { f with fbody = List.rev (SReturn (Some e, l) :: rev_tl) }
       | _ -> it)
    | other -> other
  in
  let items =
    List.map add_implicit_returns (a_fns @ a_mains @ r_fns @ r_mains)
  in
  (* generic fns (not instantiated) are not emitted in the tir :
     their body still references the type parameter (e.g. `shape.area()`)
     which the backend cannot compile. The monomorphized copies
     (fgenerics = []) replace them. *)
  let items =
    List.filter (function FItem f -> f.fgenerics = [] | _ -> true) items
  in
  (* also reinject into env.fns : Effects/Ownership iterate the table *)
  List.iter
    (function FItem f -> Hashtbl.replace env.fns f.fname f | _ -> ())
    items;
  env.items <- items
