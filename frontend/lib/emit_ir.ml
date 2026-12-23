(* Emission of the .tir format version 0.1 (versioned S-expressions) and
   reader for the round-trip : read (emit p) = sexp_of p.
   Version mandatory in the header ; a single kernel/schedule/fn per block. *)

open Ast

type sexp =
  | Atom of string
  | Str of string
  | Num of int
  | Flt of float
  | List of sexp list

(* float always rendered with a dot or an exponent *)
let fmt_float v =
  let s = Printf.sprintf "%.14g" v in
  if String.contains s '.' || String.contains s 'e' || String.contains s 'n'
  then s
  else s ^ ".0"

let rec idx_str = function
  | IVar x -> x
  | ILit n -> string_of_int n
  | IBin (op, a, b) ->
    let sym = match op with
      | Add -> "+" | Sub -> "-" | _ -> "?" in
    Printf.sprintf "(%s %s %s)" sym (idx_str a) (idx_str b)

let bin_sym = function
  | Add -> "+" | Sub -> "-" | Mul -> "*" | Div -> "/" | Mod -> "%"
  | Eq -> "==" | Ne -> "!=" | Lt -> "<" | Le -> "<=" | Gt -> ">" | Ge -> ">="
  | And -> "&&" | Or -> "||"
  | BitAnd -> "&" | BitOr -> "|" | BitXor -> "^" | Shl -> "<<" | Shr -> ">>"

let rec expr_str (e : expr) : string =
  match e with
  | ELit (LInt n, _) -> string_of_int n
  | ELit (LFloat v, _) -> fmt_float v
  | ELit (LBool true, _) -> "true"
  | ELit (LBool false, _) -> "false"
  | EVar (x, _) -> x
  | EIndex (name, idxs, _) ->
    Printf.sprintf "(%s %s)" name (String.concat " " (List.map idx_str idxs))
  | EBin (op, a, b, _) ->
    Printf.sprintf "(%s %s %s)" (bin_sym op) (expr_str a) (expr_str b)
  | EUn (Not, a, _) -> Printf.sprintf "(! %s)" (expr_str a)
  | EUn (BitNot, a, _) -> Printf.sprintf "(~ %s)" (expr_str a)
  | EUn (Neg, a, _) -> Printf.sprintf "(- %s)" (expr_str a)
  | ESum { body; var; lo; hi; _ } ->
    Printf.sprintf "(sum %s (for %s (%s %s)))"
      (expr_str body) var (expr_str lo) (expr_str hi)
  | ECall (name, args, _) ->
    Printf.sprintf "(call %s%s)" name
      (if args = [] then ""
       else " " ^ String.concat " " (List.map expr_str args))
  | ECast (t, a, _) -> Printf.sprintf "(as %s %s)" (ty_to_string t) (expr_str a)
  | EPanic (msg, _) -> Printf.sprintf "(panic %s)" (expr_str msg)
  | ETiles (a, b, _) -> Printf.sprintf "(tiles %s %s)" (expr_str a) (expr_str b)
  | ELit (LChar c, _) -> Printf.sprintf "'%c'" c
  | EString (s, _) -> Printf.sprintf "\"%s\"" s
  | EPow (a, b, _) -> Printf.sprintf "(** %s %s)" (expr_str a) (expr_str b)
  | EMethod (recv, name, args, _) ->
    Printf.sprintf "(method %s.%s%s)" (expr_str recv) name
      (if args = [] then ""
       else " " ^ String.concat " " (List.map expr_str args))
  | EOk (a, _) -> Printf.sprintf "(Ok %s)" (expr_str a)
  | EErr (a, _) -> Printf.sprintf "(Err %s)" (expr_str a)
  | ESome (a, _) -> Printf.sprintf "(Some %s)" (expr_str a)
  | ENone _ -> "None"
  | EQuestion (a, _) -> Printf.sprintf "(? %s)" (expr_str a)
  | EFail (a, _) -> Printf.sprintf "(fail %s)" (expr_str a)
  | EUnreachable _ -> "unreachable()"
  | ETodo _ -> "todo()"
  | EMatch (scrut, arms, _) ->
    Printf.sprintf "(match %s %s)" (expr_str scrut)
      (String.concat " "
         (List.map (fun (p, e, _) ->
            Printf.sprintf "(case %s %s)" (pat_str p) (expr_str e)) arms))
  | EPipe (a, b, _) -> Printf.sprintf "(|> %s %s)" (expr_str a) (expr_str b)
  | EStructLit (n, fields, _) ->
    Printf.sprintf "(structlit %s %s)" n
      (String.concat " "
         (List.map (fun (f, e) -> Printf.sprintf "(%s %s)" f (expr_str e)) fields))
  | EGetField (tname, f, recv, _) ->
    Printf.sprintf "(getfield %s %s %s)" tname f (expr_str recv)
  | EField (_, f, _) -> Printf.sprintf "(field %s)" f
  | EUnit _ -> "()" 
  | EOpCall (e, op, args, _) ->
    Printf.sprintf "(call %s::%s %s)" e op
      (String.concat " " (List.map expr_str args))
  | ESched (n, fields, _) ->
    Printf.sprintf "(schedval %s %s)" n
      (String.concat " "
         (List.map (fun (f, e) -> Printf.sprintf "(%s %s)" f (expr_str e)) fields))
  | EVed (es, _) ->
    Printf.sprintf "(vec %s)" (String.concat " " (List.map expr_str es))
  | ETuple (es, _) ->
    Printf.sprintf "(tuple %s)" (String.concat " " (List.map expr_str es))
  | ERef (a, m, _) -> Printf.sprintf "(&%s %s)" (if m then "mut" else "") (expr_str a)
  | EDeref (a, _) -> Printf.sprintf "(* %s)" (expr_str a)
  | EFold { body; var; lo; hi; init; op; _ } ->
    Printf.sprintf "(fold %s (for %s (%s %s)) %s %s)"
      (expr_str body) var (expr_str lo) (expr_str hi) (expr_str init) op
  | EClosure (b, _) -> expr_str b
  | EStringify (a, _) -> Printf.sprintf "(stringify %s)" (expr_str a)
  | ESchedPipe (s, f, args, _) ->
    Printf.sprintf "%s |> %s(%s)" (expr_str s) f
      (String.concat ", " (List.map expr_str args))
  | ESchedDefault (n, _) -> Printf.sprintf "%s.default()" n
  | ESchedComb (k, a, b, _) ->
    Printf.sprintf "%s(%s, %s)" k (expr_str a) (expr_str b)

and pat_str (p : pattern) : string =
  match p with
  | PBind (x, _) -> x
  | PWild _ -> "_"
  | PUnit _ -> "()"
  | PLit (LInt n, _) -> string_of_int n
  | PLit (LBool true, _) -> "true"
  | PLit (LBool false, _) -> "false"
  | PLit (LChar c, _) -> Printf.sprintf "'%c'" c
  | PLit _ -> "?"
  | POk (p, _) -> Printf.sprintf "(Ok %s)" (pat_str p)
  | PErr (p, _) -> Printf.sprintf "(Err %s)" (pat_str p)
  | PSome (p, _) -> Printf.sprintf "(Some %s)" (pat_str p)
  | PNone _ -> "None"
  | PTuple (ps, _) ->
    Printf.sprintf "(tuple %s)" (String.concat " " (List.map pat_str ps))

let rec stmt_str (s : stmt) : string =
  match s with
  | SOut (idxs, e, _) ->
    Printf.sprintf "(out [%s] %s)"
      (String.concat " " (List.map idx_str idxs)) (expr_str e)
  | SLet (x, mut, e, _) ->
    Printf.sprintf "(let %s%s %s)"
      (if mut then "mut " else "") x (expr_str e)
  | SIf (cond, a, b, _) ->
    Printf.sprintf "(if %s (then %s) (else %s))"
      (expr_str cond)
      (String.concat " " (List.map stmt_str a))
      (String.concat " " (List.map stmt_str b))
  | SAssign (x, e, _) -> Printf.sprintf "(assign %s %s)" x (expr_str e)
  | SWhile (cond, body, _) ->
    Printf.sprintf "(while %s %s)" (expr_str cond)
      (String.concat " " (List.map stmt_str body))
  | SLoop (body, _) ->
    Printf.sprintf "(loop %s)" (String.concat " " (List.map stmt_str body))
  | SBreak _ -> "break"
  | SContinue _ -> "continue"
  | SForIn (x, col, body, _) ->
    Printf.sprintf "(for %s %s %s)" x (expr_str col)
      (String.concat " " (List.map stmt_str body))
  | SMatch (scrut, arms, _) ->
    Printf.sprintf "(match %s %s)" (expr_str scrut)
      (String.concat " "
         (List.map (fun (p, st, _) ->
            Printf.sprintf "(case %s %s)" (pat_str p)
              (String.concat " " (List.map stmt_str st))) arms))
  | SExpr (e, _) -> Printf.sprintf "(expr %s)" (expr_str e)
  | SConst (x, e, _) -> Printf.sprintf "(const %s %s)" x (expr_str e)
  | SHandle { hin; _ } | SSchedHandle { hin; _ } ->
    String.concat " " (List.map stmt_str hin)
  | SReturn (None, _) -> "return"
  | SReturn (Some e, _) -> Printf.sprintf "(return %s)" (expr_str e)
  | SUnsafe (bl, _) -> String.concat " " (List.map stmt_str bl)

let tir_dims dims =
  "[" ^ String.concat " " (List.map dim_to_string dims) ^ "]"

let tensor_str (t : tensor) : string =
  Printf.sprintf "Tensor %s %s" (scalar_to_string t.elem) (tir_dims t.dims)

(* expression seule d'un SOut, pour l'indentation canonique *)
let out_expr_str (s : stmt) : string =
  match s with SOut (_, e, _) -> expr_str e | _ -> stmt_str s


(* Phase 2 desugaring : "a {x} b" -> "a" + x.to_string() + "b" *)
let rec desugar_expr (e : expr) : expr =
  match e with
  | ECall (name, args, loc) -> ECall (name, List.map desugar_expr args, loc)
  | EMethod (r, n, args, loc) ->
    EMethod (desugar_expr r, n, List.map desugar_expr args, loc)
  | EBin (op, a, b, loc) -> EBin (op, desugar_expr a, desugar_expr b, loc)
  | EPow (a, b, loc) -> EPow (desugar_expr a, desugar_expr b, loc)
  | EPipe (a, b, loc) -> EPipe (desugar_expr a, desugar_expr b, loc)
  | EUn (u, a, loc) -> EUn (u, desugar_expr a, loc)
  | ECast (t, a, loc) -> ECast (t, desugar_expr a, loc)
  | EOk (a, loc) -> EOk (desugar_expr a, loc)
  | EErr (a, loc) -> EErr (desugar_expr a, loc)
  | ESome (a, loc) -> ESome (desugar_expr a, loc)
  | EQuestion (a, loc) -> EQuestion (desugar_expr a, loc)
  | EFail (a, loc) -> EFail (desugar_expr a, loc)
  | EDeref (a, loc) -> EDeref (desugar_expr a, loc)
  | ERef (a, m, loc) -> ERef (desugar_expr a, m, loc)
  | EVed (es, loc) -> EVed (List.map desugar_expr es, loc)
  | ETuple (es, loc) -> ETuple (List.map desugar_expr es, loc)
  | EMatch (scrut, arms, loc) ->
    EMatch (desugar_expr scrut,
            List.map (fun (p, e2, l2) -> (p, desugar_expr e2, l2)) arms, loc)
  | EString (s, loc) when String.contains s '{' && String.contains s '}' ->
    let parts = ref [] in
    let buf = Buffer.create 16 in
    let n = String.length s in
    let i = ref 0 in
    while !i < n do
      if s.[!i] = '{' then begin
        let close = try String.index_from s (!i + 1) '}' with Not_found -> n in
        if close < n then begin
          if Buffer.length buf > 0 then
            parts := EString (Buffer.contents buf, loc) :: !parts;
          Buffer.clear buf;
          let var = String.sub s (!i + 1) (close - !i - 1) in
          parts :=
            EMethod (EVar (String.trim var, loc), "to_string", [], loc) :: !parts;
          i := close + 1
        end else incr i
      end else (Buffer.add_char buf s.[!i]; incr i)
    done;
    if Buffer.length buf > 0 then
      parts := EString (Buffer.contents buf, loc) :: !parts;
    let segments = List.rev !parts in
    (match segments with
     | [] -> e
     | x :: rest ->
       List.fold_left (fun acc seg -> EBin (Add, acc, seg, loc)) x rest)
  | other -> other

let rec ds_stmt (s : stmt) : stmt =
  match s with
  | SLet (x, m, e, l) -> SLet (x, m, desugar_expr e, l)
  | SAssign (x, e, l) -> SAssign (x, desugar_expr e, l)
  | SExpr (e, l) -> SExpr (desugar_expr e, l)
  | SConst (x, e, l) -> SConst (x, desugar_expr e, l)
  | SIf (c, a, b, l) ->
    SIf (desugar_expr c, List.map ds_stmt a, List.map ds_stmt b, l)
  | SWhile (c, b, l) -> SWhile (desugar_expr c, List.map ds_stmt b, l)
  | SLoop (b, l) -> SLoop (List.map ds_stmt b, l)
  | SForIn (x, col, b, l) -> SForIn (x, desugar_expr col, List.map ds_stmt b, l)
  | SMatch (scrut, arms, l) ->
    SMatch (desugar_expr scrut,
            List.map (fun (p, b, ll) -> (p, List.map ds_stmt b, ll)) arms, l)
  | SReturn (Some e, l) -> SReturn (Some (desugar_expr e), l)
  | other -> other

let desugar_program (p : program) : program =
  { items =
      List.map
        (function
          | FItem f -> FItem { f with fbody = List.map ds_stmt f.fbody }
          | other -> other)
        p.items }

(* canonical emission of the program *)
let emit (p : program) : string =
  let p = desugar_program p in
  let b = Buffer.create 1024 in
  (* .tir v0.2 representation of a type *)
  let rec ty_tir_str (t : t) : string =
    match t with
    | TScalar s -> scalar_to_string s
    | TTensor { elem; dims } ->
      Printf.sprintf "(Tensor %s [%s])" (scalar_to_string elem)
        (String.concat " " (List.map dim_to_string dims))
    | TBorrow u -> Printf.sprintf "(borrow %s)" (ty_tir_str u)
    | TOwned u -> Printf.sprintf "(owned %s)" (ty_tir_str u)
    | TMut u -> Printf.sprintf "(mut %s)" (ty_tir_str u)
    | TString -> "String"
    | TChar -> "char"
    | TVec u -> Printf.sprintf "(Vec %s)" (ty_tir_str u)
    | TOption u -> Printf.sprintf "(Option %s)" (ty_tir_str u)
    | TResult (a, b) -> Printf.sprintf "(Result %s %s)" (ty_tir_str a) (ty_tir_str b)
    | TTuple ts -> Printf.sprintf "(tuple %s)" (String.concat " " (List.map ty_tir_str ts))
    | TArray (u, n) -> Printf.sprintf "[%s; %d]" (ty_tir_str u) n
    | TNamed s -> s
    | TUnit -> "unit"
    | THashMap (k, v) -> Printf.sprintf "(HashMap %s %s)" (ty_tir_str k) (ty_tir_str v)
    | TBTreeMap (k, v) -> Printf.sprintf "(BTreeMap %s %s)" (ty_tir_str k) (ty_tir_str v)
    | THashSet t -> Printf.sprintf "(HashSet %s)" (ty_tir_str t)
    | TBTreeSet t -> Printf.sprintf "(BTreeSet %s)" (ty_tir_str t)
    | TVecDeque t -> Printf.sprintf "(VecDeque %s)" (ty_tir_str t)
    | TPath -> "Path" | TDuration -> "Duration" | TInstant -> "Instant"
    | TChannel t -> Printf.sprintf "(Channel %s)" (ty_tir_str t)
    | TSched -> "Schedule"
    | TApp (n, args) ->
      Printf.sprintf "(%s %s)" n (String.concat " " (List.map ty_tir_str args))
  and eff_to_string = function
    | Pure -> "Pure" | Panic -> "Panic" | IO -> "IO" | Alloc -> "Alloc"
    | FS -> "FS" | Random -> "Random" | Timeout -> "Timeout" | Fail -> "Fail"
    | Custom s -> s
  and name_of_ty = function
    | Some t -> ":" ^ ty_tir_str t
    | None -> ""
  in
  let add fmt = Printf.ksprintf (Buffer.add_string b) fmt in
  add "(module tessel\n";
  add "  (version \"0.2\")\n";
  List.iter
    (fun item ->
      match item with
      | KItem k ->
        add "  (kernel %s\n" k.kname;
        let nparams = List.length k.kparams in
        (match k.kparams with
         | [] -> add "    (params)\n"
         | [ (pn, pt, _) ] ->
           let core = match pt with
             | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) -> tensor_str t
             | TScalar s -> scalar_to_string s
             | _ -> ty_to_string pt in
           let own = match pt with TBorrow _ -> "borrow " | _ -> "owned " in
           add "    (params (%s (%s%s)))\n" pn own core
         | _ ->
           add "    (params\n";
           List.iteri
             (fun i (pn, pt, _) ->
               let core = match pt with
                 | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) -> tensor_str t
                 | TScalar s -> scalar_to_string s
                 | _ -> ty_to_string pt in
               let own = match pt with TBorrow _ -> "borrow " | _ -> "owned " in
               if i = nparams - 1 then add "      (%s (%s%s)))\n" pn own core
               else add "      (%s (%s%s))\n" pn own core)
             k.kparams);
        if k.kwhere = [] then add "    (where)\n"
        else
          add "    (where %s)\n"
            (String.concat " "
               (List.map (fun w -> Printf.sprintf "(%s Nat)" w) k.kwhere));
        (match k.kret with
         | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
           add "    (ret (owned %s))\n" (tensor_str t)
         | TScalar s -> add "    (ret (owned %s))\n" (scalar_to_string s)
         | _ -> ());
        add "    (effects%s)\n"
          (if List.mem Panic k.keffects then " (Panic)" else "");
        add "    (body\n";
        List.iter
          (fun s ->
            match s with
            | SOut (idxs, _, _) ->
              add "      (out [%s]\n        %s)\n"
                (String.concat " " (List.map idx_str idxs)) (out_expr_str s)
            | _ -> add "      %s\n" (stmt_str s))
          k.kbody;
        add "    )\n";
        add "  )\n"
      | SItem s ->
        add "  (schedule %s\n" s.sname;
        (* canonical order : target, tile, order, vectorize, parallelize, boundary *)
        let get pred = List.find_opt pred s.sfields in
        (match get (function FTarget _ -> true | _ -> false) with
         | Some (FTarget (t, _)) -> add "    (target %s)\n" t
         | _ -> add "    (target CPU)\n");
        (match get (function FTile _ -> true | _ -> false) with
         | Some (FTile (tv, _)) ->
           let dims =
             match tv with
             | TLit d -> d
             | TRef n ->
               (* existence validated by schedule_check before emission *)
               match List.find_opt
                   (function TItem t when t.tname = n -> true | _ -> false)
                   p.items with
               | Some (TItem t) -> t.tdims
               | _ -> []
           in
           add "    (tile %s)\n" (String.concat " " (List.map string_of_int dims))
         | _ -> ());
        (match get (function FOrder _ -> true | _ -> false) with
         | Some (FOrder (RowMajor, _)) -> add "    (order row_major)\n"
         | Some (FOrder (ColumnMajor, _)) -> add "    (order column_major)\n"
         | _ -> ());
        (match get (function FVectorize _ -> true | _ -> false) with
         | Some (FVectorize (v, _)) -> add "    (vectorize %d)\n" v
         | _ -> ());
        (match get (function FParallelize _ -> true | _ -> false) with
         | Some (FParallelize (true, _)) -> add "    (parallelize threads)\n"
         | Some (FParallelize (false, _)) -> add "    (parallelize none)\n"
         | _ -> ());
        (match get (function FBoundary _ -> true | _ -> false) with
         | Some (FBoundary (Clamp, _)) -> add "    (boundary clamp)\n"
         | Some (FBoundary (ZeroPad, _)) -> add "    (boundary zero_pad)\n"
         | _ -> ());
        (match get (function FShared _ -> true | _ -> false) with
         | Some (FShared (b, _)) ->
           add "    (shared %s)\n" (if b then "true" else "false")
         | _ -> ());
        add "  )\n"
      | FItem f ->
        add "  (fn %s\n" f.fname;
        if f.fparams = [] then add "    (params)\n"
        else begin
          add "    (params\n";
          List.iter
            (fun (pn, pt, mut, _) ->
              add "      (%s%s %s)\n" (if mut then "mut " else "") pn (ty_tir_str pt))
            f.fparams;
          add "    )\n"
        end;
        (match f.fret with
         | None -> add "    (ret unit)\n"
         | Some t -> add "    (ret %s)\n" (ty_tir_str t));
        add "    (effects%s)\n"
          (String.concat ""
             (List.map (fun e -> Printf.sprintf " %s" (eff_to_string e))
                f.feffects));
        add "    (body\n";
        List.iter (fun s -> add "      %s\n" (stmt_str s)) f.fbody;
        add "    )\n";
        add "  )\n"
      | PItem pl ->
        add "  (pipeline %s\n" pl.pname;
        add "    (in %s)\n" (ty_tir_str pl.pinput);
        add "    (out %s)\n" (ty_tir_str pl.poutput);
        if pl.pwhere = [] then add "    (where)\n"
        else
          add "    (where %s)\n"
            (String.concat " "
               (List.map (fun w -> Printf.sprintf "(%s Nat)" w) pl.pwhere));
        add "    (stages %s)\n" (String.concat " " pl.pstages);
        add "  )\n"
      | StItem st ->
        add "  (struct %s\n" st.sdname;
        List.iter
          (fun fld -> add "    (field %s %s)\n" fld.sfname (ty_tir_str fld.sfty))
          st.sfields;
        add "  )\n"
      | EItem e ->
        add "  (enum %s %s)\n" e.edname (String.concat " " e.evariants)
      | CItem c ->
        add "  (const %s%s %s)\n" (name_of_ty c.cty) c.cname
          (expr_str c.cvalue)
      | AItem a -> add "  (type %s %s)\n" a.aname (ty_tir_str a.aty)
      | TrItem _ | ImItem _ | MItem _ | EfItem _ | UItem _ | MnItem _ -> ()
      | TItem t ->
        add "  (tile_decl %s (%s))\n" t.tname
          (String.concat " " (List.map string_of_int t.tdims))
      | IItem (_, _, _) -> ())
    p.items;
  add ")";
  Buffer.contents b

(* ---- lecteur .tir (pour le round-trip) ---------------------------------- *)

exception TirError of string

let read_sexp (src : string) : sexp =
  let n = String.length src in
  let pos = ref 0 in
  let skip_ws () =
    while !pos < n && (src.[!pos] = ' ' || src.[!pos] = '\n' || src.[!pos] = '\t'
                       || src.[!pos] = '\r') do
      incr pos
    done
  in
  let rec parse () =
    skip_ws ();
    if !pos >= n then raise (TirError "unexpected end of file");
    match src.[!pos] with
    | '(' ->
      incr pos;
      let rec items acc =
        skip_ws ();
        if !pos < n && src.[!pos] = ')' then (incr pos; List (List.rev acc))
        else if !pos >= n then raise (TirError "unclosed parenthesis")
        else items (parse () :: acc)
      in
      items []
    | ')' -> raise (TirError "unexpected closing parenthesis")
    | '"' ->
      incr pos;
      let start = !pos in
      while !pos < n && src.[!pos] <> '"' do incr pos done;
      if !pos >= n then raise (TirError "unterminated string");
      let s = String.sub src start (!pos - start) in
      incr pos;
      Str s
    | '[' -> incr pos; Atom "["
    | ']' -> incr pos; Atom "]"
    | _ ->
      let start = !pos in
      while !pos < n && src.[!pos] <> ' ' && src.[!pos] <> '\n'
            && src.[!pos] <> '\t' && src.[!pos] <> '\r'
            && src.[!pos] <> '(' && src.[!pos] <> ')'
            && src.[!pos] <> '[' && src.[!pos] <> ']' do
        incr pos
      done;
      let tok = String.sub src start (!pos - start) in
      if tok = "" then raise (TirError "empty token");
      if tok.[0] >= '0' && tok.[0] <= '9' then begin
        if String.contains tok '.' then
          (match float_of_string_opt tok with
           | Some f -> Flt f
           | None -> Atom tok)
        else
          (match int_of_string_opt tok with
           | Some i -> Num i
           | None -> Atom tok)
      end
      else Atom tok
  in
  parse ()

(* canonical sexp of the program, for round-trip equality :
   same structure as what read_sexp produces on the emitted text. *)
let idx_sym = function Add -> "+" | Sub -> "-" | _ -> "?"

let rec idx_sexp = function
  | IVar x -> Atom x
  | ILit n -> Num n
  | IBin (op, a, b) -> List [ Atom (idx_sym op); idx_sexp a; idx_sexp b ]

let rec expr_sexp (e : expr) : sexp =
  match e with
  | EClosure (b, _) -> expr_sexp b
  | EStringify (a, _) -> List [Atom "stringify"; expr_sexp a]
  | ELit (LInt n, _) -> Num n
  | ELit (LFloat v, _) -> Flt v
  | ELit (LBool true, _) -> Atom "true"
  | ELit (LBool false, _) -> Atom "false"
  | EVar (x, _) -> Atom x
  | EIndex (name, idxs, _) ->
    List (Atom name :: List.map idx_sexp idxs)
  | EBin (op, a, b, _) ->
    List [ Atom (bin_sym op); expr_sexp a; expr_sexp b ]
  | EUn (Not, a, _) -> List [ Atom "!"; expr_sexp a ]
  | EUn (BitNot, a, _) -> List [ Atom "~"; expr_sexp a ]
  | EUn (Neg, a, _) -> List [ Atom "-"; expr_sexp a ]
  | ESum { body; var; lo; hi; _ } ->
    List [ Atom "sum"; expr_sexp body;
           List [ Atom "for"; Atom var; List [ expr_sexp lo; expr_sexp hi ] ] ]
  | ECall (name, args, _) ->
    List (Atom "call" :: Atom name :: List.map expr_sexp args)
  | ECast (t, a, _) -> List [ Atom "as"; Atom (ty_to_string t); expr_sexp a ]
  | EPanic (msg, _) -> List [ Atom "panic"; expr_sexp msg ]
  | ETiles (a, b, _) -> List [ Atom "tiles"; expr_sexp a; expr_sexp b ]
  | ELit (LChar c, _) -> Atom (String.make 1 c)
  | EString (s, _) -> Str s
  | EPow (a, b, _) -> List [ Atom "**"; expr_sexp a; expr_sexp b ]
  | EMethod (r, n, args, _) ->
    List (Atom "method" :: expr_sexp r :: Atom n :: List.map expr_sexp args)
  | EOk (a, _) -> List [ Atom "Ok"; expr_sexp a ]
  | EErr (a, _) -> List [ Atom "Err"; expr_sexp a ]
  | ESome (a, _) -> List [ Atom "Some"; expr_sexp a ]
  | ENone _ -> Atom "None"
  | EQuestion (a, _) -> List [ Atom "?"; expr_sexp a ]
  | EFail (a, _) -> List [ Atom "fail"; expr_sexp a ]
  | EUnreachable _ -> Atom "unreachable"
  | ETodo _ -> Atom "todo"
  | EMatch (scrut, arms, _) ->
    List (Atom "match" :: expr_sexp scrut
          :: List.map (fun (p, e, _) ->
                 List [ Atom "case"; pat_sexp p; expr_sexp e ]) arms)
  | EPipe (a, b, _) -> List [ Atom "|>"; expr_sexp a; expr_sexp b ]
  | EVed (es, _) -> List (Atom "vec" :: List.map expr_sexp es)
  | ETuple (es, _) -> List (Atom "tuple" :: List.map expr_sexp es)
  | ERef (a, m, _) -> List [ Atom (if m then "&mut" else "&"); expr_sexp a ]
  | EDeref (a, _) -> List [ Atom "*"; expr_sexp a ]
  | EFold { body; var; lo; hi; init; op; _ } ->
    List [ Atom "fold"; expr_sexp body;
           List [ Atom "for"; Atom var; List [ expr_sexp lo; expr_sexp hi ] ];
           expr_sexp init; Atom op ]
  | EStructLit (n, fields, _) ->
    List (Atom "structlit" :: Atom n
          :: List.map (fun (f, e) -> List [ Atom f; expr_sexp e ]) fields)
  | EGetField (t, f, r, _) ->
    List [ Atom "getfield"; Atom t; Atom f; expr_sexp r ]
  | EField (_, f, _) -> List [ Atom "field"; Atom f ]
  | ESched (n, fields, _) ->
    List (Atom "schedval" :: Atom n
          :: List.map (fun (f, e) -> List [ Atom f; expr_sexp e ]) fields)
  | EOpCall (e, op, args, _) ->
    List (Atom "opcall" :: Atom e :: Atom op :: List.map expr_sexp args)
  | EUnit _ -> Atom "()" 
  | ESchedPipe (s, f, args, _) ->
    List (Atom "schedpipe" :: expr_sexp s :: Atom f
          :: [ List (Atom "args" :: List.map expr_sexp args) ])
  | ESchedDefault (n, _) -> List [ Atom "scheddefault"; Atom n ]
  | ESchedComb (k, a, b, _) ->
    List [ Atom "schedcomb"; Atom k; expr_sexp a; expr_sexp b ]

and pat_sexp (p : pattern) : sexp =
  match p with
  | PBind (x, _) -> Atom x
  | PWild _ -> Atom "_"
  | PUnit _ -> Atom "()"
  | PLit (LInt n, _) -> Num n
  | PLit (LBool true, _) -> Atom "true"
  | PLit (LBool false, _) -> Atom "false"
  | PLit (LChar c, _) -> Atom (String.make 1 c)
  | PLit _ -> Atom "?"
  | POk (p, _) -> List [ Atom "Ok"; pat_sexp p ]
  | PErr (p, _) -> List [ Atom "Err"; pat_sexp p ]
  | PSome (p, _) -> List [ Atom "Some"; pat_sexp p ]
  | PNone _ -> Atom "None"
  | PTuple (ps, _) -> List (Atom "tuple" :: List.map pat_sexp ps)

let rec stmt_sexp (s : stmt) : sexp =
  match s with
  | SUnsafe (bl, _) ->
    List (Atom "seq" :: List.map stmt_sexp bl)
  | SOut (idxs, e, _) ->
    List (Atom "out" :: Atom "["
          :: List.map idx_sexp idxs
          @ [ Atom "]" ; expr_sexp e ])
  | SLet (x, mut, e, _) ->
    List (Atom "let" :: (if mut then [ Atom "mut" ] else []) @ [ Atom x; expr_sexp e ])
  | SIf (c, a, b, _) ->
    List [ Atom "if"; expr_sexp c;
           List (Atom "then" :: List.map stmt_sexp a);
           List (Atom "else" :: List.map stmt_sexp b) ]
  | SAssign (x, e, _) -> List [ Atom "assign"; Atom x; expr_sexp e ]
  | SWhile (c, body, _) ->
    List [ Atom "while"; expr_sexp c;
           List (Atom "do" :: List.map stmt_sexp body) ]
  | SLoop (body, _) -> List (Atom "loop" :: List.map stmt_sexp body)
  | SBreak _ -> Atom "break"
  | SContinue _ -> Atom "continue"
  | SForIn (x, col, body, _) ->
    List [ Atom "for"; Atom x; expr_sexp col;
           List (Atom "do" :: List.map stmt_sexp body) ]
  | SMatch (scrut, arms, _) ->
    List (Atom "match" :: expr_sexp scrut
          :: List.map (fun (p, st, _) ->
                 List [ Atom "case"; pat_sexp p;
                        List (Atom "do" :: List.map stmt_sexp st) ]) arms)
  | SExpr (e, _) -> expr_sexp e
  | SConst (x, e, _) -> List [ Atom "const"; Atom x; expr_sexp e ]
  | SHandle { hin; _ } | SSchedHandle { hin; _ } ->
    List (Atom "handle" :: List.map stmt_sexp hin)
  | SReturn (None, _) -> Atom "return"
  | SReturn (Some e, _) -> List [ Atom "return"; expr_sexp e ]

let tensor_atoms (t : tensor) =
  Atom "Tensor" :: Atom (scalar_to_string t.elem)
  :: Atom "["
  :: List.map (fun d -> Atom (dim_to_string d)) t.dims
  @ [ Atom "]" ]

let sexp_of_program (p : program) : sexp =
  let kernel_sexp (k : kernel) =
    let params =
      List (Atom "params"
            :: List.map
                 (fun (pn, pt, _) ->
                   let own = match pt with
                     | TBorrow _ -> Atom "borrow" | _ -> Atom "owned" in
                   let core_atoms = match pt with
                     | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
                       tensor_atoms t
                     | TScalar s -> [ Atom (scalar_to_string s) ]
                     | _ -> [ Atom (ty_to_string pt) ] in
                   List [ Atom pn; List (own :: core_atoms) ])
                 k.kparams)
    in
    let where =
      List (Atom "where"
            :: List.map (fun w -> List [ Atom w; Atom "Nat" ]) k.kwhere)
    in
    let ret =
      match k.kret with
      | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
        List [ Atom "ret"; List (Atom "owned" :: tensor_atoms t) ]
      | TScalar s ->
        List [ Atom "ret"; List [ Atom "owned"; Atom (scalar_to_string s) ] ]
      | _ -> List [ Atom "ret"; List [ Atom "owned"; Atom "()" ] ]
    in
    let effects =
      List (Atom "effects"
            :: (if List.mem Panic k.keffects then [ Atom "Panic" ] else []))
    in
    let body = List (Atom "body" :: List.map stmt_sexp k.kbody) in
    List (Atom "kernel" :: Atom k.kname :: params :: where :: ret :: effects :: body :: [])
  in
  let schedule_sexp (s : schedule) =
    let field = function
      | FTile (tv, _) ->
        let dims = match tv with
          | TLit d -> d
          | TRef n ->
            (match List.find_opt
                   (function TItem t when t.tname = n -> true | _ -> false)
                   p.items with
             | Some (TItem t) -> t.tdims
             | _ -> []) in
        List (Atom "tile" :: List.map (fun d -> Num d) dims)
      | FOrder (RowMajor, _) -> List [ Atom "order"; Atom "row_major" ]
      | FOrder (ColumnMajor, _) -> List [ Atom "order"; Atom "column_major" ]
      | FVectorize (v, _) -> List [ Atom "vectorize"; Num v ]
      | FParallelize (true, _) -> List [ Atom "parallelize"; Atom "threads" ]
      | FParallelize (false, _) -> List [ Atom "parallelize"; Atom "none" ]
      | FTarget (t, _) -> List [ Atom "target"; Atom t ]
      | FBoundary (Clamp, _) -> List [ Atom "boundary"; Atom "clamp" ]
      | FBoundary (ZeroPad, _) -> List [ Atom "boundary"; Atom "zero_pad" ]
      | FShared (b, _) -> List [ Atom "shared"; Atom (if b then "true" else "false") ]
    in
    let get pred = List.find_opt pred s.sfields in
    let target_field =
      match get (function FTarget _ -> true | _ -> false) with
      | Some f -> Some f
      | None -> Some (FTarget ("CPU", s.sloc))   (* canonical default *) in
    let ordered =
      [ target_field;
        get (function FTile _ -> true | _ -> false);
        get (function FOrder _ -> true | _ -> false);
        get (function FVectorize _ -> true | _ -> false);
        get (function FParallelize _ -> true | _ -> false);
        get (function FBoundary _ -> true | _ -> false);
        get (function FShared _ -> true | _ -> false) ]
      |> List.filter_map (fun x -> x)
      |> List.map field
    in
    List (Atom "schedule" :: Atom s.sname :: ordered)
  in
  List
    (Atom "module" :: Atom "tessel"
     :: List [ Atom "version"; Str "0.2" ]
     :: List.filter_map
          (fun item ->
            match item with
            | KItem k -> Some (kernel_sexp k)
            | SItem s -> Some (schedule_sexp s)
            | _ -> None)
          p.items)
