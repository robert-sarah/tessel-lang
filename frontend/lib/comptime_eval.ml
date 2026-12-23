(* Phase 4 : comptime evaluator.
   Interprets integer expressions : literals, binops, if, calls to
   fns marked comptime, variables (params and consts already evaluated).
   Output : (IntVal n | FloatVal f | StrVal s | UnitVal).
   Limits : no I/O, 10s time limit, integer result embeddable
   in the binary. *)

open Ast

let dummy_loc = { file = "<comptime>"; line = 0; col = 0; end_line = 0; end_col = 0 }

type value =
  | IntVal of int64
  | FloatVal of float
  | StrVal of string
  | UnitVal

exception Comptime_error of string

let iv = function IntVal n -> n | v -> raise (Comptime_error ("comptime : integer expected, found " ^ (match v with IntVal _ -> "other" | _ -> "?")))

type env = {
  cfns : (string, fn) Hashtbl.t;          (* comptime fns *)
  cvars : (string, value) Hashtbl.t;      (* resolved consts + params *)
  mutable steps : int;                    (* guard (10s ≈ 10M steps) *)
}

let create () = { cfns = Hashtbl.create 8; cvars = Hashtbl.create 8; steps = 0 }

let collect (e : env) (items : item list) : unit =
  List.iter
    (function
      | FItem f when f.fcomptime -> Hashtbl.replace e.cfns f.fname f
      | _ -> ())
    items

let rec eval_expr (e : env) (ex : expr) : value =
  e.steps <- e.steps + 1;
  if e.steps > 10_000_000 then
    raise (Comptime_error "comptime : time limit exceeded (10s)");
  match ex with
  | ELit (LInt n, _) -> IntVal (Int64.of_int n)
  | ELit (LFloat f, _) -> FloatVal f
  | EString (s, _) -> StrVal s
  | ELit (LBool b, _) -> IntVal (if b then 1L else 0L)
  | EVar (v, _) ->
    (match Hashtbl.find_opt e.cvars v with
     | Some v -> v
     | None -> raise (Comptime_error ("comptime : unknown variable `" ^ v ^ "`")))
  | EBin (op, a, b, _) ->
    let va = eval_expr e a in
    let vb = eval_expr e b in
    (match op with
     | Add -> IntVal (Int64.add (iv va) (iv vb))
     | Sub -> IntVal (Int64.sub (iv va) (iv vb))
     | Mul -> IntVal (Int64.mul (iv va) (iv vb))
     | Div -> if iv vb = 0L then raise (Comptime_error "comptime : division by zero")
              else IntVal (Int64.div (iv va) (iv vb))
     | Mod -> IntVal (Int64.rem (iv va) (iv vb))
     | Lt -> IntVal (if iv va < iv vb then 1L else 0L)
     | Gt -> IntVal (if iv va > iv vb then 1L else 0L)
     | Le -> IntVal (if iv va <= iv vb then 1L else 0L)
     | Ge -> IntVal (if iv va >= iv vb then 1L else 0L)
     | Eq -> IntVal (if iv va = iv vb then 1L else 0L)
     | Ne -> IntVal (if iv va <> iv vb then 1L else 0L)
     | _ -> raise (Comptime_error "comptime : unsupported operator"))
  | EUn (Not, a, _) -> IntVal (if iv (eval_expr e a) = 0L then 1L else 0L)
  | EUn (Neg, a, _) -> IntVal (Int64.neg (iv (eval_expr e a)))
  | ECall (name, args, _) ->
    (match Hashtbl.find_opt e.cfns name with
     | None -> raise (Comptime_error ("comptime : unknown or non-comptime fn `" ^ name ^ "`"))
     | Some f ->
       if List.length args <> List.length f.fparams then
         raise (Comptime_error ("comptime : arity " ^ name));
       let saved = List.map (fun (pn, _, _, _) ->
         (pn, Hashtbl.find_opt e.cvars pn)) f.fparams in
       List.iter2
         (fun (a : expr) (pn, _, _, _) ->
           Hashtbl.replace e.cvars pn (eval_expr e a))
         args f.fparams;
       let v = eval_stmts e f.fbody in
       (* exact scope restoration *)
       List.iter (fun (pn, old) ->
         match old with Some ov -> Hashtbl.replace e.cvars pn ov | None -> Hashtbl.remove e.cvars pn)
         saved;
       v)
  | _ -> raise (Comptime_error "comptime : unsupported expression")

and eval_stmts (e : env) (bl : stmt list) : value =
  let result = ref None in
  List.iter
    (fun st ->
      match !result with
      | Some _ -> ()
      | None ->
        (match st with
         | SExpr (ex, _) -> result := Some (eval_expr e ex)
         | SLet (v, _, ex, _) -> Hashtbl.replace e.cvars v (eval_expr e ex)
         | SReturn (Some ex, _) -> result := Some (eval_expr e ex)
         | SReturn (None, _) -> result := Some UnitVal
         | SIf (c, a, b, _) ->
           if iv (eval_expr e c) <> 0L then result := Some (eval_stmts e a)
           else result := Some (eval_stmts e b)
         | SUnsafe (bl, _) -> ignore (eval_stmts e bl)
         | _ -> raise (Comptime_error "comptime : unsupported stmt")))
    bl;
  match !result with
  | Some v -> v
  | None -> UnitVal

(* evaluates a comptime const *)
let eval_const (e : env) (c : const_decl) : value = eval_expr e c.cvalue

(* evaluates all comptime consts and substitutes their uses in the bodies *)
let run_consts (prog : program) : program =
  let items = prog.items in
  let e = create () in
  collect e items;
  let vals : (string, value) Hashtbl.t = Hashtbl.create 8 in
  List.iter
    (function
      | CItem c when c.ccomptime ->
        (try Hashtbl.replace vals c.cname (eval_const e c)
         with Comptime_error msg ->
           Printf.eprintf "E-COMPTIME-001: %s\n" msg)
      | _ -> ())
    items;
  let lit_of (v : value) : expr =
    match v with
    | IntVal n -> ELit (LInt (Int64.to_int n), dummy_loc)
    | FloatVal f -> ELit (LFloat f, dummy_loc)
    | StrVal s -> EString (s, dummy_loc)
    | UnitVal -> EUnit dummy_loc
  in
  let rec sub_ex (ex : expr) : expr =
    match ex with
    | EVar (v, _l) ->
      (match Hashtbl.find_opt vals v with
       | Some v -> lit_of v
       | None -> ex)
    | EBin (op, a, b, l) -> EBin (op, sub_ex a, sub_ex b, l)
    | EUn (op, a, l) -> EUn (op, sub_ex a, l)
    | ECall (n, as_, l) -> ECall (n, List.map sub_ex as_, l)
    | EMethod (r, m, as_, l) -> EMethod (sub_ex r, m, List.map sub_ex as_, l)
    | other -> other
  in
  let rec sub_st (s : stmt) : stmt =
    match s with
    | SExpr (ex, l) -> SExpr (sub_ex ex, l)
    | SLet (v, mu, ex, l) -> SLet (v, mu, sub_ex ex, l)
    | SIf (c, a, b, l) -> SIf (sub_ex c, List.map sub_st a, List.map sub_st b, l)
    | SWhile (c, bl, l) -> SWhile (sub_ex c, List.map sub_st bl, l)
    | SLoop (bl, l) -> SLoop (List.map sub_st bl, l)
    | SReturn (ex, l) -> SReturn (Option.map sub_ex ex, l)
    | SMatch (scrut, arms, l) ->
      SMatch (sub_ex scrut,
              List.map (fun (p, bl, ll) -> (p, List.map sub_st bl, ll)) arms, l)
    | SHandle h ->
      SHandle { harms = h.harms; hin = List.map sub_st h.hin; hloc = h.hloc }
    | other -> other
  in
  { items =
      List.map
        (function
          | FItem f when not f.fcomptime ->
            FItem { f with fbody = List.map sub_st f.fbody }
          | other -> other)
        items }