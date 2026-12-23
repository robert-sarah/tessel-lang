(* Phase 4 : hygienic macro expansion.
   - definitions collected from prog.items (MnItem)
   - a call `name(args...)` in statement position is replaced by the
     macro body with the parameters substituted
   - a call in a `let v = name(args...)` : the body is substituted, then
     the last expression-statement of each branch is converted to
     `let v = expr` (result capture)
   - hygiene : variables INTRODUCED by the body (local lets) are
     alpha-renamed with a unique counter per expansion
   - stringify(expr) : textual rendering of the argument
   - limited recursion (depth 8), no runtime eval *)

open Ast

type env = {
  macros : (string, macro_decl) Hashtbl.t;
  mutable counter : int;
}

let create () = { macros = Hashtbl.create 8; counter = 0 }

let collect (e : env) (items : item list) : unit =
  List.iter
    (function
      | MnItem m -> Hashtbl.replace e.macros m.mn_name m
      | _ -> ())
    items

(* --- stringify : approximate textual rendering of an expression ---------- *)
let rec expr_to_string (e : expr) : string =
  match e with
  | ELit (LInt n, _) -> string_of_int n
  | ELit (LFloat f, _) -> Printf.sprintf "%.6g" f
  | EString (s, _) -> Printf.sprintf "%S" s
  | ELit (LBool b, _) -> if b then "true" else "false"
  | EVar (v, _) -> v
  | EBin (op, a, b, _) ->
    let op_s =
      match op with
      | Add -> "+" | Sub -> "-" | Mul -> "*" | Div -> "/" | Mod -> "%"
      | Eq -> "==" | Ne -> "!=" | Lt -> "<" | Le -> "<=" | Gt -> ">" | Ge -> ">="
      | And -> "&&" | Or -> "||"
      | BitAnd -> "&" | BitOr -> "|" | BitXor -> "^" | Shl -> "<<" | Shr -> ">>" in
    Printf.sprintf "%s %s %s" (expr_to_string a) op_s (expr_to_string b)
  | EUn (op, a, _) -> Printf.sprintf "%s%s" (unop_to_string op) (expr_to_string a)
  | ECall (name, args, _) ->
    Printf.sprintf "%s(%s)" name
      (String.concat ", " (List.map expr_to_string args))
  | EMethod (r, m, args, _) ->
    Printf.sprintf "%s.%s(%s)" (expr_to_string r) m
      (String.concat ", " (List.map expr_to_string args))
  | _other -> "<expr>"

(* --- substitution of params and stringify -------------------------------- *)
let rec subst (params : (string * expr) list) (e : expr) : expr =
  match e with
  | EVar (v, _) ->
    (match List.assoc_opt v params with Some arg -> arg | None -> e)
  | EStringify (inner, l) -> EString (expr_to_string inner, l)
  | ECall (("stringify" | "stringify!"), [inner], cl) ->
    EString (expr_to_string inner, cl)
  | ELit _ | EString _ -> e
  | EBin (op, a, b, l) -> EBin (op, subst params a, subst params b, l)
  | EUn (op, a, l) -> EUn (op, subst params a, l)
  | ECall (name, args, l) -> ECall (name, List.map (subst params) args, l)
  | EMethod (r, m, args, l) ->
    EMethod (subst params r, m, List.map (subst params) args, l)
  | EQuestion (q, l) -> EQuestion (subst params q, l)
  | EPanic (msg, l) -> EPanic (subst params msg, l)
  | other -> other

let rec subst_stmt (params : (string * expr) list) (s : stmt) : stmt =
  match s with
  | SExpr (e, l) -> SExpr (subst params e, l)
  | SLet (v, mutable_, e, l) -> SLet (v, mutable_, subst params e, l)
  | SIf (c, a, b, l) ->
    SIf (subst params c, List.map (subst_stmt params) a,
         List.map (subst_stmt params) b, l)
  | SWhile (c, bl, l) -> SWhile (subst params c, List.map (subst_stmt params) bl, l)
  | SLoop (bl, l) -> SLoop (List.map (subst_stmt params) bl, l)
  | SReturn (e, l) -> SReturn (Option.map (subst params) e, l)
  | SMatch (scrut, arms, l) ->
    SMatch (subst params scrut,
            List.map (fun (p, bl, ll) -> (p, List.map (subst_stmt params) bl, ll)) arms,
            l)
  | SHandle h ->
    SHandle { harms = List.map (fun (op, sigs, bl) ->
                (op, sigs, List.map (subst_stmt params) bl)) h.harms;
              hin = List.map (subst_stmt params) h.hin;
              hloc = h.hloc }
  | other -> other

(* --- hygiene : rename the local lets introduced by the body -------------- *)
let rename_locals (tag : string) (params : string list) (bl : stmt list) : stmt list =
  let rec rs (s : stmt) : stmt =
    match s with
    | SLet (v, mu, ex, l) when not (List.mem v params) ->
      SLet (v ^ tag, mu, ex, l)
    | SIf (c, a, b, l) -> SIf (c, List.map rs a, List.map rs b, l)
    | SWhile (c, bl2, l) -> SWhile (c, List.map rs bl2, l)
    | other -> other
  in
  List.map rs bl

(* --- expansion ---------------------------------------------------------- *)
let expand_call (e : env) (name : string) (args : expr list) (_loc0 : loc)
    (depth : int) : stmt list option =
  if depth > 8 then None
  else
    match Hashtbl.find_opt e.macros name with
    | None -> None
    | Some m ->
      if List.length args <> List.length m.mn_params then
        Error.raise_
          (Error.mk ~code:"E-MACRO-001"
             ~msg:(Printf.sprintf "macro `%s` called with %d argument(s), expected %d"
                     name (List.length args) (List.length m.mn_params))
             ~loc:_loc0
             ~hints:[Printf.sprintf "use `%s(a, ...)` with exactly %d argument(s)"
                       name (List.length m.mn_params)] ())
      else begin
        e.counter <- e.counter + 1;
        let tag = Printf.sprintf "__m%d" e.counter in
        let params = List.combine m.mn_params args in
        Some
          (m.mn_body
           |> rename_locals tag m.mn_params
           |> List.map (subst_stmt params))
      end

(* result capture into a variable : terminal SExprs become
   SLet(v, expr) — recursive in the if branches *)
let rec bind_result (v : string) (mu : bool) (bl : stmt list) : stmt list =
  match List.rev bl with
  | SExpr (ex, l) :: rest_rev ->
    List.rev (SLet (v, mu, ex, l) :: rest_rev)
  | SIf (c, a, b, l) :: rest_rev ->
    List.rev
      (SIf (c, bind_result v mu a, bind_result v mu b, l) :: rest_rev)
  | other_rev -> List.rev other_rev

(* --- walk : expansion inside function bodies ---------------------------- *)
let rec expand_stmt (e : env) (s : stmt) (depth : int) : stmt list =
  match s with
  | SLet (v, mu, ECall (name, args, l), l2) when depth < 8 ->
    (match expand_call e name args l depth with
     | Some bl ->
       (* hygiene : the captured variable is renamed so as not to shadow
          the one from the call-site *)
       (* capture under the call-site name : later references
          to `v` (e.g. m.to_string) remain valid *)
       bind_result v mu
         (List.concat_map (fun x -> expand_stmt e x (depth + 1)) bl)
     | None -> [ SLet (v, mu, rw_expr e (ECall (name, args, l)) depth, l2) ])
  | SExpr (ECall (name, args, l), _) when depth < 8 ->
    (match expand_call e name args l depth with
     | Some bl -> List.concat_map (fun x -> expand_stmt e x (depth + 1)) bl
     | None -> [ SExpr (rw_expr e (ECall (name, args, l)) depth, l) ])
  | SLet (v, mu, ex, l) -> [ SLet (v, mu, rw_expr e ex depth, l) ]
  | SExpr (ex, l) -> [ SExpr (rw_expr e ex depth, l) ]
  | SIf (c, a, b, l) ->
    [ SIf (rw_expr e c depth,
           List.concat_map (fun x -> expand_stmt e x depth) a,
           List.concat_map (fun x -> expand_stmt e x depth) b, l) ]
  | SWhile (c, bl, l) ->
    [ SWhile (rw_expr e c depth,
              List.concat_map (fun x -> expand_stmt e x depth) bl, l) ]
  | SLoop (bl, l) ->
    [ SLoop (List.concat_map (fun x -> expand_stmt e x depth) bl, l) ]
  | SReturn (ex, l) -> [ SReturn (Option.map (fun x -> rw_expr e x depth) ex, l) ]
  | SMatch (scrut, arms, l) ->
    [ SMatch (rw_expr e scrut depth,
              List.map (fun (p, bl, ll) ->
                (p, List.concat_map (fun x -> expand_stmt e x depth) bl, ll)) arms, l) ]
  | SHandle h ->
    [ SHandle { harms = List.map (fun (op, sigs, bl) ->
                  (op, sigs,
                   List.concat_map (fun x -> expand_stmt e x depth) bl)) h.harms;
                hin = List.concat_map (fun x -> expand_stmt e x depth) h.hin;
                hloc = h.hloc } ]
  | SUnsafe (bl, l) ->
    [ SUnsafe (List.concat_map (fun x -> expand_stmt e x depth) bl, l) ]
  | other -> [ other ]

and rw_expr (e : env) (ex : expr) (depth : int) : expr =
  match ex with
  | ECall (("stringify" | "stringify!"), [inner], cl) ->
    EString (expr_to_string inner, cl)
  | ECall (name, args, l) ->
    let args' = List.map (fun a -> rw_expr e a depth) args in
    ECall (name, args', l)
  | EBin (op, a, b, l) -> EBin (op, rw_expr e a depth, rw_expr e b depth, l)
  | EUn (op, a, l) -> EUn (op, rw_expr e a depth, l)
  | EMethod (r, m, as_, l) ->
    EMethod (rw_expr e r depth, m, List.map (fun a -> rw_expr e a depth) as_, l)
  | EQuestion (q, l) -> EQuestion (rw_expr e q depth, l)
  | EPanic (msg, l) -> EPanic (rw_expr e msg depth, l)
  | EStringify (inner, l) -> EString (expr_to_string inner, l)
  | other -> other

let run (prog : program) : program =
  let e = create () in
  collect e prog.items;
  let items =
    List.map
      (function
        | FItem f when not f.fcomptime ->
          FItem { f with fbody =
                    List.concat_map (fun x -> expand_stmt e x 0) f.fbody }
        | other -> other)
      prog.items
  in
  { items = items }
