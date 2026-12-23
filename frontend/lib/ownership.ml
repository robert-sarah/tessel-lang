(* Minimal borrow checking (scope-based, without mut in Phase 1) :
   - `owned T` = transfer : passing a tensor to an owned parameter moves it
   - using (indexing or passing again) a moved tensor -> E-OWN-001
   - the same tensor passed twice in the same call -> E-OWN-002
   - borrow = read-only : does not move, but cannot follow a move *)

open Ast

type octx = {
  moved : (string, loc) Hashtbl.t;          (* name -> place of the move *)
  kernels : (string, kernel) Hashtbl.t;
  mutable errors : int;
}

let is_moved c name = Hashtbl.mem c.moved name
let mark_moved c name loc = Hashtbl.replace c.moved name loc

let err_use_after_move c name loc moved_at =
  ignore c;
  Error.raise_
    (Error.mk ~code:Error.e_own_1
       ~msg:(Printf.sprintf "use after move of `%s`" name)
       ~loc
       ~expected:(Some ("state", Printf.sprintf "`%s` still owns its value" name))
       ~found:(Some ("state", Printf.sprintf "moved at line %d" moved_at.line))
       ~hints:[Printf.sprintf "an `owned` transfer empties `%s`; take a `borrow` parameter instead"
                 name] ())

let err_double_borrow c name loc =
  ignore c;
  Error.raise_
    (Error.mk ~code:Error.e_own_2
       ~msg:(Printf.sprintf "double borrow of `%s` in the same call" name)
       ~loc
       ~expected:(Some ("aliasing", "at most one tensor argument per call"))
       ~found:(Some ("aliasing", Printf.sprintf "`%s` appears twice" name))
       ~hints:[Printf.sprintf "Phase 1 forbids aliasing the same value in one call; rename or split the call"
               ] ())

(* analyze the calls of an expression, mark the moves *)
let rec scan_expr c e =
  match e with
  | ECall (name, args, loc) ->
    (match Hashtbl.find_opt c.kernels name with
     | Some k ->
       (* double borrow : same var twice in the call *)
       let seen = Hashtbl.create 8 in
       List.iter
         (fun a ->
           match a with
           | EVar (v, _) ->
             if is_moved c v then err_use_after_move c v loc (Hashtbl.find c.moved v);
             if Hashtbl.mem seen v then err_double_borrow c v loc
             else Hashtbl.replace seen v ();
           | EIndex (v, _, aloc) ->
             if is_moved c v then err_use_after_move c v aloc (Hashtbl.find c.moved v)
           | _ -> ())
         args;
       (* moves : owned params receiving an EVar *)
       List.iter2
         (fun a (_, pt, _) ->
           let owned_param =
             match pt with TOwned _ -> true | _ -> false in
           match a, owned_param with
           | EVar (v, _), true -> mark_moved c v loc
           | _ -> ())
         args
         k.kparams
     | None -> ());
    List.iter (scan_expr c) args
  | EIndex (v, _, loc) ->
    if is_moved c v then err_use_after_move c v loc (Hashtbl.find c.moved v)
  | EBin (_, a, b, _) -> scan_expr c a; scan_expr c b
  | EUn (_, a, _) -> scan_expr c a
  | ECast (_, a, _) -> scan_expr c a
  | ETiles (a, b, _) -> scan_expr c a; scan_expr c b
  | ESum { body; _ } -> scan_expr c body
  | _ -> ()

let rec check_stmt c (s : stmt) =
  match s with
  | SOut (_, e, _) -> scan_expr c e
  | SLet (name, _mut, e, loc) ->
    scan_expr c e;
    (* the result of a kernel call is a fresh owned *)
    ignore name; ignore loc
  | SIf (_, a, b, _) ->
    (* conservative : a move in a branch counts for the whole body
       (entries made in c.moved in the branches persist) *)
    List.iter (check_stmt c) a;
    List.iter (check_stmt c) b
  | _ -> ()

let check_kernel (k : kernel) (kernels : (string, kernel) Hashtbl.t) =
  let c = { moved = Hashtbl.create 8; kernels; errors = 0 } in
  (* owned params can be moved ; borrow params cannot *)
  List.iter (fun (pn, pt, _) ->
      match pt with TOwned _ -> () | _ -> ignore pn) k.kparams;
  List.iter (check_stmt c) k.kbody

(* ---- Phase 2 : borrows in fn bodies ------------------------------------- *)

(* non-copy : initialized by String::from / methods / String literals /
   Ok / Err / Some / Vec *)
let noncopy_init (e : expr) : bool =
  let rec go = function
    | EString _ | EOk _ | EErr _ | ESome _ | EVed _ -> true
    | ECall (name, _, _) ->
      String.length name >= 12 && String.sub name 0 12 = "String::from"
    | EMethod (_, "to_uppercase", _, _) | EMethod (_, "split", _, _)
    | EMethod (_, "trim", _, _) -> true
    | ECast (_, a, _) -> go a
    | _ -> false
  in
  go e

let check_fn_ownership (f : fn) : unit =
  (* target -> list of variables borrowing it, with mutability *)
  let borrows : (string, (string * bool) list) Hashtbl.t = Hashtbl.create 8 in
  let noncopy : (string, unit) Hashtbl.t = Hashtbl.create 8 in
  let rec go (stmts : stmt list) =
    List.iter
      (fun (s : stmt) ->
        match s with
        | SLet (name, _, e, _) ->
          (match e with
           | ERef (EVar (x, _), is_mut, loc) ->
             let existing = Hashtbl.find_opt borrows x |> Option.value ~default:[] in
             if is_mut && List.exists (fun (_, m) -> m) existing then
               Error.raise_
                 (Error.mk ~code:Error.e_own3
                    ~msg:(Printf.sprintf
                            "double mutable borrow : `%s` is already mut-borrowed by `%s`"
                            x (fst (List.find (fun (_, m) -> m) existing)))
                    ~loc
                    ~expected:(Some ("1 mutable borrow", "exclusivity rule"))
                    ~found:(Some ("2nd mutable borrow", Printf.sprintf "`%s`" name))
                    ~hints:[Printf.sprintf "end the first borrow before `&mut %s`" x] ())
             else if not is_mut && List.exists (fun (_, m) -> m) existing then
               Error.raise_
                 (Error.mk ~code:Error.e_own3
                    ~msg:(Printf.sprintf
                            "immutable borrow during a mutable borrow on `%s`" x)
                    ~loc
                    ~expected:(Some ("immutable borrow", "mut exclusivity"))
                    ~found:(Some ("immutable borrow", Printf.sprintf "`%s`" name))
                    ~hints:["a mutable borrow excludes any other borrow"] ())
             else Hashtbl.replace borrows x (existing @ [ (name, is_mut) ])
           | EVar (x, loc) when Hashtbl.mem noncopy x ->
             (* move while borrowed ? *)
             (match Hashtbl.find_opt borrows x with
              | Some bs when bs <> [] ->
                Error.raise_
                  (Error.mk ~code:Error.e_own4
                     ~msg:(Printf.sprintf
                             "move of `%s` while it is borrowed by `%s`"
                             x (fst (List.hd bs)))
                     ~loc
                     ~expected:(Some ("no live borrow", "move rule"))
                     ~found:(Some
                               (Printf.sprintf "%d live borrow(s)" (List.length bs),
                                "at the time of the move"))
                     ~hints:[Printf.sprintf "clone explicitly : `let %s = %s.clone()`"
                               name x] ())
              | _ -> ());
             Hashtbl.replace noncopy name ()
           | other when noncopy_init other -> Hashtbl.replace noncopy name ()
           | _ -> ())
        | SAssign (name, e, _) ->
          if noncopy_init e then Hashtbl.replace noncopy name ()
        | SIf (_, a, b, _) -> go a; go b
        | SWhile (_, body, _) | SLoop (body, _) | SForIn (_, _, body, _) -> go body
        | SMatch (_, arms, _) ->
          List.iter (fun (_, body, _) -> go body) arms
        | _ -> ())
      stmts
  in
  go f.fbody

let run (env : Resolve.env) : unit =
  Hashtbl.iter (fun _ k -> check_kernel k env.kernels) env.kernels;
  Hashtbl.iter (fun _ f -> check_fn_ownership f) env.fns;
  match env.main_fn with
  | Some f ->
    let c = { moved = Hashtbl.create 8; kernels = env.kernels; errors = 0 } in
    List.iter (check_stmt c) f.fbody
  | None -> ()
