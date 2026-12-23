(* Bidirectional typechecker.
   Phase 1 : kernels (scalars, frozen promotion, see spec/decisions.md).
   Phase 2 : fn bodies typed over the full `t` (String, Vec, Option,
   Result, tuples...), extended `as` conversions, std methods.

   Promotion rules (kernels) :
   - a literal adapts to its context : 2.0 with f32 -> f32, 4 with u8 -> i32
   - u8/u32/Nat promoted to i32 in arithmetic ; usize stays usize
   - bool forbidden in arithmetic ; float x non-literal integer -> E-TYPE-001 *)

open Ast

type val_kind =
  | KTensor of tensor          (* param or let bound to a kernel call *)
  | KScalar of scalar          (* scalar let *)
  | KIndex                     (* index var : out, sum *)
  | KNat                       (* where-clause variable *)
  | KVal of t                  (* Phase 2 variable : full type *)
  | KMut of t                  (* mutable variable *)
  | KBorrow of t               (* borrow of an existing variable *)

type call_info = { params_ty : t list; ret_ty : tensor }

type vctx = {
  values : (string, val_kind) Hashtbl.t;
  kernels : (string, kernel) Hashtbl.t;
  pipelines : (string, pipeline) Hashtbl.t;
  fns : (string, fn) Hashtbl.t;
  structs : (string, struct_decl) Hashtbl.t;
  effects : (string, effect_decl) Hashtbl.t;
  methods : (string * string, string * trait_method) Hashtbl.t;
  dispatch : (loc, string) Hashtbl.t;      (* loc EMethod -> mangled fn *)
  getfield : (loc, string * string) Hashtbl.t; (* loc EField -> (struct, field) *)
  in_kernel : bool;
  kname : string;
}

let ty_name_of (t : t) : string =
  match t with
  | TNamed s -> s
  | _ -> "?" 

let err_type ~loc ~op ?(expected : (string * string) option = None)
    ?(found : (string * string) option = None) ?(hints = []) () =
  Error.raise_
    (Error.mk ~code:Error.e_type
       ~msg:(Printf.sprintf "incompatible types in `%s`" op)
       ~loc ~expected ~found ~hints ())

let err_conv ~loc ~from ~to_ () =
  Error.raise_
    (Error.mk ~code:Error.e_type3
	       ~msg:(Printf.sprintf "invalid conversion : %s to %s" from to_)
	       ~loc
	       ~expected:(Some (to_, "target type of `as`"))
	       ~found:(Some (from, "source type"))
	       ~hints:["valid conversions : numeric types among themselves, String <-> i32, String <-> f32"] ())

let scalar_class = function
  | F32 | F64 -> `Float
  | I32 | U8 | U32 | Nat -> `Int
  | Usize -> `Usize
  | Ptr -> `Usize
  | Bool -> `Bool

let origin_of_val name = function
  | KTensor t -> Printf.sprintf "from `%s` : Tensor<%s, %s>"
      name (scalar_to_string t.elem) (dims_to_string t.dims)
  | KScalar s -> Printf.sprintf "from `%s` : %s" name (scalar_to_string s)
  | KIndex -> Printf.sprintf "from `%s` : index" name
  | KNat -> Printf.sprintf "from `%s` : Nat" name
  | KVal t | KMut t | KBorrow t ->
    Printf.sprintf "from `%s` : %s" name (ty_to_string t)

let mkloc = { file = ""; line = 1; col = 1; end_line = 1; end_col = 1 }

(* ---- helpers for full types ---------------------------------------------- *)

let scalar_t s = TScalar s
let as_scalar (t : t) : scalar option =
  match t with TScalar s -> Some s | _ -> None

let is_numeric (t : t) =
  match as_scalar t with
  | Some s -> scalar_class s <> `Bool
  | None -> false

let type_of_string_val = TString

(* ---- kernel typechecker (scalars, unchanged in Phase 1) ------------------ *)

(* type of a scalar expression ; expected is used for literal adaptation *)
let rec ty_of_expr c ?(expected : scalar option) (e : expr) : scalar * string =
  match e with
  | ELit (LInt _, _) ->
    (match expected with Some s -> (s, "literal") | None -> (I32, "literal"))
  | EClosure (_, _) | EStringify (_, _) ->
    (I32, "expression Phase 4")
  | ESchedPipe (_, _, _, _) | ESchedDefault (_, _) | ESchedComb (_, _, _, _) ->
    (I32, "schedule (value)")
  | ELit (LFloat _, _) ->
    (match expected with
     | Some (F32 | F64) as s -> (Option.get s, "literal")
     | _ -> (F64, "literal"))
  | ELit (LBool _, _) -> (Bool, "literal")
  | ELit (LChar _, _) -> (I32, "char")
  | EString (_, _) -> (I32, "String (non-scalar content)")
  | EVar (x, loc) ->
    (match Hashtbl.find_opt c.values x with
     | Some (KScalar s) -> (s, origin_of_val x (KScalar s))
     | Some (KMut t) | Some (KVal t) | Some (KBorrow t) ->
       (match as_scalar t with
        | Some s -> (s, origin_of_val x (KVal t))
        | None ->
          Error.raise_
            (Error.mk ~code:Error.e_type
               ~msg:(Printf.sprintf "`%s` : %s is not a scalar" x (ty_to_string t))
               ~loc ~hints:[] ()))
     | Some KNat -> (Nat, origin_of_val x KNat)
     | Some KIndex -> (I32, origin_of_val x KIndex)
     | Some (KTensor _) ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:(Printf.sprintf "`%s` is a tensor and cannot be used as a scalar" x)
            ~loc
            ~hints:[Printf.sprintf "index it: `%s[i]`" x] ())
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown variable `%s`" x)
            ~loc
            ~hints:["declare it with `let` or check the spelling"] ()))
  | EIndex (name, idxs, loc) ->
    (match Hashtbl.find_opt c.values name with
     | Some (KTensor t) ->
       check_indices c name t idxs loc;
       (t.elem, Printf.sprintf "from `%s` : element of Tensor<%s, %s>"
          name (scalar_to_string t.elem) (dims_to_string t.dims))
     | Some _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:(Printf.sprintf "`%s` is not a tensor and cannot be indexed" name)
            ~loc
            ~hints:["only Tensor values support indexing"] ())
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown tensor `%s`" name)
            ~loc
            ~hints:["tensor values come from kernel parameters or `let` bindings"] ()))
  | EUn (Not, a, loc) ->
    let (s, o) = ty_of_expr c a in
    if s <> Bool then
      err_type ~loc ~op:"!"
        ~expected:(Some ("bool", "operand of `!`"))
        ~found:(Some (scalar_to_string s, o))
        ~hints:["`!` applies to bool values only"] ();
    (Bool, "bool")
  | EUn ((Neg | BitNot), a, loc) ->
    let (s, o) = ty_of_expr c a in
    (match scalar_class s with
     | `Bool ->
       err_type ~loc ~op:"unary"
         ~expected:(Some ("numeric", "operand"))
         ~found:(Some (scalar_to_string s, o))
         ~hints:["bool cannot be negated"] ()
     | _ -> (s, o))
  | ECast (target, a, loc) ->
    let (sa, o) = ty_of_expr c a in
    if sa = Bool && not (is_numeric target) && target <> TString then
      err_type ~loc ~op:"as"
        ~expected:(Some ("numeric", "operand of `as`"))
        ~found:(Some (scalar_to_string sa, o))
        ~hints:["bool cannot be cast; use `if` to select values"] ();
    (match target with
     | TScalar s -> (s, Printf.sprintf "as %s" (scalar_to_string s))
     | TString ->
       (* String <- i32/f32/char/bool : extended Phase 2 conversions *)
       if is_numeric (TScalar sa) || sa = Bool || target = TString then
         (I32, "as String (stored as conversion identifier)")
       else
         err_conv ~loc ~from:(scalar_to_string sa) ~to_:"String" ()
     | _ ->
       err_conv ~loc
         ~from:(scalar_to_string sa)
         ~to_:(ty_to_string target) ())
  | EPanic _ -> (Bool (* bottom : accepted everywhere *), "panic()")
  | ESum { body; var; lo; hi; eloc = _loc } ->
    check_int_ish c lo "sum bound";
    check_int_ish c hi "sum bound";
    Hashtbl.add c.values var KIndex;
    let (s, o) = ty_of_expr c ?expected:expected body in
    Hashtbl.remove c.values var;
    (s, o)
  | ETiles (_, _, _) -> (I32, "tiles()")
  | ECall ("tessel_thread_spawn", _, _) -> (Usize, "thread spawn")
  | ECall (("await" | "__tessel_await" | "async::await" | "std::async::await" | "send" | "channel::send"), _, _) ->
    (I32, "async builtin (checked by Phase 4)")
  | ECall ("tessel_thread_join", _, _) -> (Usize, "thread join")
  | EMethod (_, "join", [], _) -> (Usize, "thread join")
  | ECall (name, args, loc) ->
    (match Hashtbl.find_opt c.kernels name with
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown kernel `%s`" name)
            ~loc
            ~hints:["kernels must be defined before use in this unit"] ())
     | Some k ->
       check_call_args c k args loc;
       (k.kret |> ty_of_ret, Printf.sprintf "return of `%s`" name))
  | EBin ((And | Or) as op, a, b, loc) ->
    let op_s = binop_to_string op in
    let (sa, oa) = ty_of_expr c a in
    let (sb, ob) = ty_of_expr c b in
    if sa <> Bool || sb <> Bool then
      err_type ~loc ~op:op_s
        ~expected:(Some (scalar_to_string sa, oa))
        ~found:(Some (scalar_to_string sb, ob))
        ~hints:[Printf.sprintf "`%s` applies to bool values only" op_s] ();
    (Bool, "bool")
  | EBin ((Eq | Ne | Lt | Le | Gt | Ge) as op, a, b, loc) ->
    let op_s = binop_to_string op in
    let (sa, oa) = ty_of_expr c a in
    let (sb, ob) = ty_of_expr c b in
    check_binop_operands ~loc ~op:op_s ~oa ~sa ~ob ~sb ();
    (Bool, "bool")
  | EBin (op, a, b, loc) ->
    let op_s = binop_to_string op in
    (* integer literal x float : the literal adapts (both orders) *)
    let lit_int = function ELit (LInt _, _) -> true | _ -> false in
    let (sa0, oa) = ty_of_expr c a in
    let (sb0, ob) = ty_of_expr c ?expected:(Some sa0) b in
    let (sa, sb, oa, ob) =
      if lit_int a && scalar_class sb0 = `Float && scalar_class sa0 <> `Float then
        (sb0, sb0, ob, ob)
      else if lit_int b && scalar_class sa0 = `Float && scalar_class sb0 <> `Float then
        (sa0, sa0, oa, oa)
      else (sa0, sb0, oa, ob)
    in
    check_binop_operands ~loc ~op:op_s ~oa ~sa ~ob ~sb ();
    (result_scalar sa sb, Printf.sprintf "result of `%s`" op_s)
  | EUnit _ | EMethod _ | EOk _ | EErr _ | ESome _ | ENone _ | EQuestion _
  | EFail _ | EUnreachable _ | ETodo _ | EMatch _ | EPipe _ | EVed _ | ETuple _
  | ERef _ | EDeref _ | EFold _ | EPow _ | EStructLit _ | EField _
  | EGetField _ | ESched _ | EOpCall _ ->
    Error.raise_
      (Error.mk ~code:Error.e_type
         ~msg:"non-scalar expression in a kernel"
         ~loc:(loc_of_expr e)
         ~hints:["Phase 1 kernels stay scalar ; String/Vec/Result are reserved for fns"] ())

and ty_of_ret (t : t) : scalar =
  match t with
  | TTensor { elem; _ } | TBorrow (TTensor { elem; _ }) | TOwned (TTensor { elem; _ }) -> elem
  | TScalar s -> s
  | _ -> Bool

and result_scalar a b =
  match scalar_class a, scalar_class b with
  | `Float, _ | _, `Float ->
    if a = F32 || b = F32 then F32 else F64
  | `Usize, `Usize -> Usize
  | _ -> I32

and check_binop_operands ~loc ~op ~oa ~sa ~ob ~sb () =
  match scalar_class sa, scalar_class sb with
  | `Bool, _ | _, `Bool ->
    err_type ~loc ~op
      ~expected:(Some (scalar_to_string sa, oa))
      ~found:(Some (scalar_to_string sb, ob))
      ~hints:[Printf.sprintf "bool cannot be used in `%s`; use `if` to select values" op] ()
  | `Float, `Int | `Int, `Float ->
    err_type ~loc ~op
      ~expected:(Some (scalar_to_string sa, oa))
      ~found:(Some (scalar_to_string sb, ob))
      ~hints:[Printf.sprintf "add an explicit conversion: `%s as %s`"
                (if scalar_class sa = `Float then "the integer operand" else "the float operand")
                (scalar_to_string sa)] ()
  | `Usize, `Usize | `Int, `Int | `Float, `Float -> ()
  | `Usize, _ | _, `Usize ->
    err_type ~loc ~op
      ~expected:(Some (scalar_to_string sa, oa))
      ~found:(Some (scalar_to_string sb, ob))
      ~hints:["usize mixes only with usize; convert with `as`"] ()

and check_indices c name t idxs loc =
  if List.length idxs > List.length t.dims then
    Error.raise_
      (Error.mk ~code:Error.e_shape
         ~msg:(Printf.sprintf "too many indices in `%s`" name)
         ~loc
         ~hints:[Printf.sprintf "`%s` has rank %d" name (List.length t.dims)] ());
  List.iter (fun i -> check_int_ish c (idx_as_expr i) "index") idxs

and idx_as_expr = function
  | IVar x -> EVar (x, mkloc)
  | ILit n -> ELit (LInt n, mkloc)
  | IBin (op, a, b) -> EBin (op, idx_as_expr a, idx_as_expr b, mkloc)

and check_int_ish c e what =
  let (s, _) = ty_of_expr c e in
  match scalar_class s with
  | `Int | `Usize -> ()
  | `Float | `Bool ->
    Error.raise_
      (Error.mk ~code:Error.e_type
         ~msg:(Printf.sprintf "%s must be an integer" what)
         ~loc:(loc_of_expr e)
         ~expected:(Some ("integer", Printf.sprintf "type required by `%s`" what))
         ~found:(Some (scalar_to_string s, "expression type"))
         ~hints:["indices and loop bounds are integer values"] ())

and loc_of_expr (e : expr) : loc =
  match e with
  | ELit (_, l) | EVar (_, l) | EIndex (_, _, l) | EBin (_, _, _, l)
  | EUn (_, _, l) | ECall (_, _, l) | ECast (_, _, l) | EPanic (_, l)
  | ETiles (_, _, l) | EPow (_, _, l) | EString (_, l) | EMethod (_, _, _, l)
  | EOk (_, l) | EErr (_, l) | ESome (_, l) | ENone l | EQuestion (_, l)
  | EFail (_, l) | EUnreachable l | ETodo l | EMatch (_, _, l) | EPipe (_, _, l)
  | EVed (_, l) | ETuple (_, l) | ERef (_, _, l) | EDeref (_, l) -> l
  | EStructLit (_, _, l) | EField (_, _, l) | EGetField (_, _, _, l)
  | ESched (_, _, l) | EOpCall (_, _, _, l) | EUnit l -> l
  | ESchedPipe (_, _, _, l) | ESchedDefault (_, l) | ESchedComb (_, _, _, l) -> l
  | ESum { eloc; _ } | EFold { eloc; _ } -> eloc
  | EClosure (_, l) | EStringify (_, l) -> l

and check_call_args c (k : kernel) args loc =
  let n_params = List.length k.kparams in
  if List.length args <> n_params then
    Error.raise_
      (Error.mk ~code:Error.e_type4
         ~msg:(Printf.sprintf "wrong number of arguments to `%s`" k.kname)
         ~loc
         ~expected:(Some ("count", Printf.sprintf "%d arguments" n_params))
         ~found:(Some ("count", Printf.sprintf "%d arguments" (List.length args)))
         ~hints:[Printf.sprintf "`%s` takes %d parameter(s)" k.kname n_params] ());
  let rec iteri2 f i a b =
    match a, b with
    | [], _ | _, [] -> ()
    | x :: ax, y :: bx -> f i x y; iteri2 f (i + 1) ax bx
  in
  iteri2
    (fun _i (arg : expr) (pn, pt, _) ->
      let param_core =
        match pt with
        | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) -> Some x
        | TScalar s -> Some ({ elem = s; dims = [] } : tensor)
        | _ -> None
      in
      match param_core with
      | None -> ()
      | Some { elem; dims } ->
        if dims = [] && elem <> Bool then begin
          let (sa, oa) = ty_of_expr c arg in
          if sa <> elem then
            err_type ~loc ~op:(Printf.sprintf "call to `%s`" k.kname)
              ~expected:(Some (scalar_to_string elem, Printf.sprintf "parameter `%s`" pn))
              ~found:(Some (scalar_to_string sa, oa))
              ~hints:[Printf.sprintf "parameter `%s` expects `%s`" pn (scalar_to_string elem)] ()
        end
        else begin
          match arg with
          | EVar (an, aloc) ->
            (match Hashtbl.find_opt c.values an with
             | Some (KTensor t) ->
               if t.elem <> elem || List.length t.dims <> List.length dims then
                 err_type ~loc:aloc ~op:(Printf.sprintf "call to `%s`" k.kname)
                   ~expected:(Some (Printf.sprintf "Tensor<%s, rank %d>"
                                (scalar_to_string elem) (List.length dims),
                              Printf.sprintf "parameter `%s`" pn))
                   ~found:(Some (Printf.sprintf "Tensor<%s, rank %d>"
                             (scalar_to_string t.elem) (List.length t.dims),
                           Printf.sprintf "from `%s`" an))
                   ~hints:[Printf.sprintf "parameter `%s` must match element type and rank"
                              pn] ()
             | Some _ ->
               Error.raise_
                 (Error.mk ~code:Error.e_type
                    ~msg:(Printf.sprintf "`%s` is not a tensor" an)
                    ~loc:aloc
                    ~hints:[Printf.sprintf "parameter `%s` expects a Tensor" pn] ())
             | None ->
               Error.raise_
                 (Error.mk ~code:Error.e_parse
                    ~msg:(Printf.sprintf "unknown tensor `%s`" an)
                    ~loc:aloc
                    ~hints:[Printf.sprintf "tensor arguments come from kernel parameters or `let`"] ()))
          | _ ->
            Error.raise_
              (Error.mk ~code:Error.e_type
                 ~msg:(Printf.sprintf "tensor argument to `%s` must be a variable" k.kname)
                 ~loc:(loc_of_expr arg)
                 ~expected:(Some (Printf.sprintf "Tensor for `%s`" pn, "tensor argument"))
                 ~hints:["pass a tensor by name; expressions are reserved for Phase 2"] ())
        end)
    0
    args
    k.kparams

(* storage compatibility against the ret element *)
let store_compatible ~loc ret_elem expr_elem =
  match scalar_class ret_elem, scalar_class expr_elem with
  | `Bool, `Bool -> ()
  | `Bool, _ | _, `Bool ->
    err_type ~loc ~op:"out[i] = ..."
      ~expected:(Some (scalar_to_string ret_elem, "element type of the output"))
      ~found:(Some (scalar_to_string expr_elem, "expression type"))
      ~hints:["bool cannot be stored in a tensor"] ()
  | `Float, `Int ->
    (* implicit i32 -> f32, documented *)
    ()
  | `Int, `Float ->
    err_type ~loc ~op:"out[i] = ..."
      ~expected:(Some (scalar_to_string ret_elem, "element type of the output"))
      ~found:(Some (scalar_to_string expr_elem, "expression type"))
      ~hints:["add an explicit conversion: `expr as u8`"] ()
  | _ -> ()

(* ---- Phase 2 typechecker : fn bodies over `t` ----------------------------- *)

let type_error ~loc ~msg ?(expected = None) ?(found = None) ?(hints = []) () =
  Error.raise_
    (Error.mk ~code:Error.e_type ~msg ~loc ~expected ~found ~hints ())

(* signatures of std methods by receiver *)
let method_sig (recv : t) (name : string) (args : t list)
    (loc : loc) : t =
  match recv, name with
  | TString, "to_uppercase" -> TString
  | TString, "trim" -> TString
  | TString, "len" -> TScalar I32
  | TString, "split" ->
    (match args with
     | [ TString ] -> TVec TString
     | [ a ] ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"split expects a String separator"
            ~loc
            ~expected:(Some ("String", "argument of `split`"))
            ~found:(Some (ty_to_string a, "argument found"))
            ~hints:["split(s : String) -> Vec<String>"] ())
     | _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"split expects 1 argument"
            ~loc ~hints:["split(sep) -> Vec<String>"] ()))
  | TString, "parse" -> TResult (TScalar I32, TString)
  | TScalar (I32 | U8 | F32 | F64 | Bool), "to_string" -> TString
  | TVec u, "push" ->
    (match args with
     | [ a ] when a = u -> TUnit
     | [ a ] ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"push : incompatible element type"
            ~loc
            ~expected:(Some (ty_to_string u, "element of the Vec"))
            ~found:(Some (ty_to_string a, "argument"))
            ~hints:[] ())
     | _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"push expects 1 argument"
            ~loc ~hints:[] ()))
  | TVec u, "pop" -> TOption u
  | TVec _, "len" -> TScalar I32
  (* no-op : identity iterator, the for-in iterates the Vec directly *)
  | TVec u, "iter" -> TVec u
  (* opaque Instant returned by time::instant_now *)
  | TNamed "Instant", "elapsed_ms" -> TScalar I32
  | TOption _, "is_some" -> TScalar Bool
  | TOption u, "unwrap_or" ->
    (match args with
     | [ a ] when a = u -> u
     | [ a ] ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"unwrap_or : incompatible type"
            ~loc ~expected:(Some (ty_to_string u, "fallback value"))
            ~found:(Some (ty_to_string a, "argument")) ~hints:[] ())
     | _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"unwrap_or expects 1 argument" ~loc ~hints:[] ()))
  | TResult _, "is_ok" -> TScalar Bool
  | TResult (a, _), "unwrap_or" ->
    (match args with
     | [ x ] when x = a -> a
     | _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"unwrap_or : incompatible type"
            ~loc ~hints:[] ()))
  | _ ->
    Error.raise_
      (Error.mk ~code:Error.e_type
         ~msg:(Printf.sprintf "unknown method `%s` for %s" name (ty_to_string recv))
         ~loc
         ~hints:["std methods : to_uppercase, split, len, to_string, push, pop, is_some, is_ok, unwrap_or"] ())

(* minimal std effects : (name, required effects) *)
let std_effects (name : string) : eff list option =
  match name with
  | "println" | "io::println" -> Some [ IO ]
  | "io::read_image" -> Some [ IO; FS; Alloc ]
  | "io::write_image" -> Some [ IO; FS; Alloc ]
  | "fs::read" | "fs::write" -> Some [ FS; Alloc ]
  | "fs::exists" | "fs::size" -> Some [ FS ]
  | "String::from" -> Some [ Alloc ]
  | "math::sqrt" | "math::abs" | "math::pow" | "math::sin" | "math::cos" -> Some []
  | "math::powi" | "math::min" | "math::max" -> Some []
  | "str::upper" | "str::lower" | "str::reverse" | "str::repeat"
  | "str::concat" | "str::replace" | "str::split_get" -> Some [ Alloc ]
  | "str::len" | "str::contains" | "str::starts" | "str::ends" -> Some []
  | "time::now" -> Some []
  | "time::unix_ms" -> Some []
  | "time::instant_now" | "time::instant_elapsed_ms" -> Some []
  | "tensor::zeros" | "tensor::ones" | "tensor::from_slice" -> Some [ Alloc ]
  | "time::sleep_ms" -> Some [ IO ]
  | "random::seed" | "random::next" | "random::range" -> Some []
  | "app::args_count" | "app::arg" -> Some [ IO ]
  | "app::exit" -> Some [ IO ]
  | "json::get" -> Some [ Alloc ]
  | "canvas::new" | "canvas::w" | "canvas::h" | "canvas::set_pixel"
  | "canvas::fill" | "canvas::fill_rect" | "canvas::line"
  | "canvas::render_ansi" | "canvas::render_html"
  | "canvas::text" | "canvas::circle" | "canvas::fill_circle"
  | "canvas::stroke_rect" -> Some [ IO; Alloc ]
  | "http::get11" -> Some [ IO ]
  | _ -> None

let std_ty (name : string) : t option =
  match name with
  | "println" | "io::println" -> Some TUnit
  | "String::from" -> Some TString
  | "math::sqrt" | "math::abs" | "math::pow" | "math::sin" | "math::cos"
  | "math::floor" | "math::ceil" -> Some (TScalar F64)
  | "math::powi" | "math::min" | "math::max" -> Some (TScalar I32)
  | "str::upper" | "str::lower" | "str::reverse" | "str::repeat"
  | "str::concat" | "str::replace" | "str::split_get" | "fs::read"
  | "json::get" -> Some TString
  | "str::len" | "str::contains" | "str::starts" | "str::ends"
  | "fs::exists" | "fs::size" | "fs::write"
  | "time::unix_ms" | "random::next" | "random::range" | "app::args_count"
  | "canvas::w" | "canvas::h" -> Some (TScalar I32)
  | "time::now" -> Some (TScalar F64)
  | "tensor::zeros" | "tensor::ones" | "tensor::from_slice"
    -> Some (TVec (TScalar F32))
  | "time::instant_now" -> Some (TNamed "Instant")
  | "time::instant_elapsed_ms" -> Some (TScalar I32)
  | "random::seed" | "app::exit" | "time::sleep_ms"
  | "canvas::new" | "canvas::set_pixel" | "canvas::fill"
  | "canvas::fill_rect" | "canvas::line" | "canvas::render_ansi"
  | "canvas::render_html" | "canvas::text" | "canvas::circle"
  | "canvas::fill_circle" | "canvas::stroke_rect" -> Some TUnit
  | "http::get11" | "http::get" | "net::http_get" -> Some TString
  | "io::read_image" -> Some (TResult (TNamed "Image", TString))
  | "io::write_image" -> Some (TResult (TUnit, TString))
  | _ -> None

let rec ty_of_fn_call c name args loc : t =
  (* std table has PRIORITY : Resolve may register wrappers without
     effects in env.fns ; without this, str::/http::/json:: would type as TUnit *)
  match std_ty name with
  | Some t -> t
  | None ->
  match Hashtbl.find_opt c.fns name with
  | Some f ->
    if List.length args <> List.length f.fparams then
      Error.raise_
        (Error.mk ~code:Error.e_type4
           ~msg:(Printf.sprintf "wrong number of arguments to `%s`" name)
           ~loc ~hints:[Printf.sprintf "`%s` takes %d parameter(s)"
                          name (List.length f.fparams)] ());
    List.iter2
      (fun (arg : expr) (_pn, pt, _mut, _l) ->
        let at = ty_of_val c arg in
        let float_lit = function
          | ELit (LFloat _, _) -> true | _ -> false in
        let at = match at, pt with
          | TScalar I32, TScalar s when scalar_class s = `Float -> TScalar s
          | TScalar F64, TScalar F32 when float_lit arg -> TScalar F32
          (* pass by reference : implicit deref of a borrow at the call site
             (fn params are stored non-borrow by the parser) ;
             &mut exclusivity is checked in phase 4 (E-OWN-005) *)
          | TBorrow u, _ -> u
          | _ -> at in
        (* generic parameter (T or borrow T) : any concrete type fits *)
        let generics = List.map fst f.fgenerics in
        let is_generic_param (t : t) : bool =
          match t with
          | TNamed tv -> List.mem tv generics
          | TBorrow (TNamed tv) | TOwned (TNamed tv) -> List.mem tv generics
          | _ -> false
        in
        (* R3 : `Schedule` (TNamed) ≡ schedule value (TSched) *)
        let norm_ty (t : t) : t =
          match t with TNamed "Schedule" -> TSched | _ -> t
        in
        if norm_ty at <> norm_ty pt && not (is_generic_param pt) then
          Error.raise_
            (Error.mk ~code:Error.e_type
               ~msg:(Printf.sprintf "incompatible argument for `%s`" name)
               ~loc:(loc_of_expr arg)
               ~expected:(Some (ty_to_string pt, "parameter"))
               ~found:(Some (ty_to_string at, "argument found"))
               ~hints:[] ()))
      args f.fparams;
    (match f.fret with Some t -> t | None -> TUnit)
  | None ->
    (match Hashtbl.find_opt c.pipelines name with
     | Some p -> p.poutput
     | None ->
       (match std_effects name with
        | Some _ ->
          (match name with
           | "println" | "io::println" -> TUnit
           | "String::from" -> TString
           | "math::sqrt" -> TScalar F64
           | "math::abs" -> TScalar F64
           | "math::pow" -> TScalar F64
           | "math::sin" | "math::cos" -> TScalar F64
           | "math::powi" | "math::min" | "math::max" -> TScalar I32
           | "math::floor" | "math::ceil" -> TScalar F64
           | "str::upper" | "str::lower" | "str::reverse" | "str::repeat"
           | "str::concat" | "str::replace" | "str::split_get" -> TString
           | "str::len" | "str::contains" | "str::starts" | "str::ends" -> TScalar I32
           | "fs::exists" | "fs::size" | "fs::write" -> TScalar I32
           | "fs::read" -> TString
           | "json::get" -> TString
           | "canvas::new" -> TNamed "Canvas"
           | "canvas::w" | "canvas::h" -> TScalar I32
           | "canvas::circle" | "canvas::fill_circle"
           | "canvas::stroke_rect" | "canvas::render_ansi"
           | "canvas::render_html" -> TUnit
           | "time::unix_ms" -> TScalar I32
           | "tensor::zeros" | "tensor::ones" | "tensor::from_slice"
             -> TVec (TScalar F32)
           | "time::instant_now" -> TNamed "Instant"
           | "time::instant_elapsed_ms" -> TScalar I32
           | "random::next" | "random::range" | "app::args_count" -> TScalar I32
           | "app::arg" -> TString
           | "time::now" -> TScalar F64
           | "io::read_image" -> TResult (TNamed "Image", TString)
           | "io::write_image" -> TResult (TUnit, TString)
           | "http::get11" | "http::get" | "net::http_get" -> TString
           | _ -> TUnit)
        | None when name = "resume" || name = "abort" ->
          (* resume/abort are only valid inside an effect handler ;
             scope checking is done in phase 4 (E-EFFECT-004) *)
          TUnit
        | None ->
          Error.raise_
            (Error.mk ~code:Error.e_parse
               ~msg:(Printf.sprintf "unknown function `%s`" name)
               ~loc
               ~hints:["fns defined in the unit, pipelines, or std:: (io, fs, string, vec, option, result, math, time, tensor, str, json, canvas, random, app)"] ())))

(* full type of an expression inside a fn body *)
and ty_of_val (c : vctx) ?(expected : t option) (e : expr) : t =
  match e with
  | ELit (LInt _, _) ->
    (match expected with
     | Some (TScalar s) when scalar_class s <> `Bool -> TScalar s
     | _ -> TScalar I32)
  | ELit (LFloat _, _) ->
    (match expected with
     | Some (TScalar (F32 | F64)) as t -> Option.get t
     | _ -> TScalar F64)
  | ELit (LBool _, _) -> TScalar Bool
  | ELit (LChar _, _) -> TChar
  | EString (_, _) -> TString
  | EVar (x, loc) ->
    (match Hashtbl.find_opt c.values x with
     | Some (KVal t) | Some (KMut t) -> t
     | Some (KBorrow t) -> t
     | Some (KScalar s) -> TScalar s
     | Some KNat -> TScalar Nat
     | Some KIndex -> TScalar I32
     | Some (KTensor t) -> TTensor t
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown variable `%s`" x)
            ~loc ~hints:["declare it with `let` or check the spelling"] ()))
  | EIndex (name, idxs, loc) ->
    (match Hashtbl.find_opt c.values name with
     | Some (KTensor t) ->
       check_indices c name t idxs loc;
       TScalar t.elem
     | Some _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:(Printf.sprintf "`%s` is not a tensor" name)
            ~loc ~hints:["only Tensor values can be indexed"] ())
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown tensor `%s`" name)
            ~loc ~hints:[] ()))
  | ECall ("tessel_thread_spawn", _, _) -> TScalar Usize
  | ECall (("await" | "__tessel_await" | "async::await" | "std::async::await" | "send" | "channel::send"), _, _) ->
    TScalar I32
  | ECall ("tessel_thread_join", _, _) -> TScalar Usize
  | EMethod (_, "join", [], _) -> TScalar Usize
  | EMethod (recv_e, name, args, loc) ->
    (match recv_e with
     | EVar (m, _) when not (Hashtbl.mem c.values m)
                        && List.mem m
                             [ "io"; "fs"; "math"; "str"; "time"; "random";
                               "app"; "json"; "http"; "net"; "canvas";
                               "String"; "collections" ] ->
       (* `str::len(s)` is parsed as EMethod(EVar "str", "len", ...) : this is
          a std module-qualified call, to be typed as `str::len` *)
       ty_of_fn_call c (m ^ "::" ^ name) args loc
     | _ ->
    let rt = ty_of_val c recv_e in
    let rt = (match rt with TBorrow u -> u | TOwned u -> u | _ -> rt) in
    let ats = List.map (ty_of_val c) args in
    (match Hashtbl.find_opt c.methods (ty_name_of rt, name) with
     | Some (mangled, _m) ->
       Hashtbl.replace c.dispatch loc mangled;
       (match Hashtbl.find_opt c.fns mangled with
        | Some f -> (match f.fret with Some t -> t | None -> TUnit)
        | None -> TUnit)
     | None -> method_sig rt name ats loc))
  | ECall (name, args, loc) -> ty_of_fn_call c name args loc
  | EOpCall (e, op, args, loc) ->
    let ats = List.map (ty_of_val c) args in
    (match Hashtbl.find_opt c.effects e with
     | Some eff ->
       (match List.find_opt (fun o -> o.eoname = op) eff.efops with
        | Some o ->
          if List.length ats <> List.length o.eoparams then
            Error.raise_
              (Error.mk ~code:Error.e_type4
                 ~msg:(Printf.sprintf "operation `%s::%s` : %d argument(s) expected, %d found"
                         e op (List.length o.eoparams) (List.length ats))
                 ~loc ~hints:[] ());
          o.eoret
        | None ->
          Error.raise_
            (Error.mk ~code:Error.e_parse
               ~msg:(Printf.sprintf "unknown operation `%s` in effect `%s`" op e)
               ~loc
               ~hints:[Printf.sprintf "declared operations : %s"
                         (String.concat ", " (List.map (fun o -> o.eoname) eff.efops))] ()))
     | None ->
       (* possibly a module call (internal::helper) : the lowering
          rewrites it ; otherwise Effects will raise E-EFFECT-002.
          Std module-qualified calls (str::len, http::get11, ...) are
          EOpCall : type them via the std table, not TUnit. *)
       (match std_ty (e ^ "::" ^ op) with
        | Some t -> t
        | None ->
          (* inline mod fn : registered under the mangled name mod__fn ;
             otherwise leave TUnit (thread::spawn/await have a special
             lowering in phase 3) *)
          let mangled = e ^ "__" ^ op in
          if Hashtbl.mem c.fns mangled then
            ty_of_fn_call c mangled args loc
          else
            TUnit))
  | EStructLit (n, fields, loc) ->
    (match Hashtbl.find_opt c.structs n with
     | Some st ->
       if List.length fields <> List.length st.sfields then
         Error.raise_
           (Error.mk ~code:Error.e_type
              ~msg:(Printf.sprintf "literal `%s` : %d field(s) expected, %d given"
                      n (List.length st.sfields) (List.length fields))
              ~loc ~hints:[] ());
       List.iter
         (fun (f, e) ->
           match List.find_opt (fun sf -> sf.sfname = f) st.sfields with
           | Some sf ->
             let et = ty_of_val c ?expected:(Some sf.sfty) e in
             if et <> sf.sfty && not (is_numeric sf.sfty && is_numeric et) then
               Error.raise_
                 (Error.mk ~code:Error.e_type
                    ~msg:(Printf.sprintf "field `%s` : %s expected, %s found"
                            f (ty_to_string sf.sfty) (ty_to_string et))
                    ~loc ~hints:[] ())
           | None ->
             Error.raise_
               (Error.mk ~code:Error.e_type
                  ~msg:(Printf.sprintf "unknown field `%s` in `%s`" f n)
                  ~loc
                  ~hints:[Printf.sprintf "fields : %s"
                            (String.concat ", " (List.map (fun x -> x.sfname) st.sfields))] ()))
         fields;
       TNamed n
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:(Printf.sprintf "unknown struct `%s`" n)
            ~loc ~hints:[Printf.sprintf "declare `struct %s { ... }`" n] ()))
  | EField (recv, f, loc) ->
    let rt = ty_of_val c recv in
    let rt = (match rt with TBorrow u -> u | _ -> rt) in
    let tname = ty_name_of rt in
    if tname = "?" then
      Error.raise_
        (Error.mk ~code:Error.e_type
           ~msg:(Printf.sprintf "field access `%s` on a non-struct" f)
           ~loc ~hints:[] ())
    else begin
      match Hashtbl.find_opt c.structs tname with
      | Some st ->
        (match List.find_opt (fun sf -> sf.sfname = f) st.sfields with
         | Some sf ->
           Hashtbl.replace c.getfield loc (tname, f);
           sf.sfty
         | None ->
           Error.raise_
             (Error.mk ~code:Error.e_type
                ~msg:(Printf.sprintf "unknown field `%s` in `%s`" f tname)
                ~loc ~hints:[] ()))
      | None ->
        Error.raise_
          (Error.mk ~code:Error.e_type
             ~msg:(Printf.sprintf "unknown struct `%s`" tname) ~loc ~hints:[] ())
    end
  | EGetField (_, _, recv, _) -> ty_of_val c recv
  | ESched (_, _, _) -> TSched
  | EOk (a, _) ->
    (match expected with
     | Some (TResult (t, e2)) -> TResult (ty_of_val c ?expected:(Some t) a, e2)
     | _ -> TResult (ty_of_val c a, TString))
  | EErr (a, _) ->
    (match expected with
     | Some (TResult (t, e2)) -> TResult (t, ty_of_val c ?expected:(Some e2) a)
     | _ -> TResult (TString, ty_of_val c a))
  | ESome (a, _) ->
    (match expected with
     | Some (TOption t) -> TOption (ty_of_val c ?expected:(Some t) a)
     | _ -> TOption (ty_of_val c a))
  | ENone _ ->
    (match expected with
     | Some t -> t
     | None -> TOption (TScalar I32))
  | EQuestion (a, loc) ->
    let at = ty_of_val c a in
    (match at with
     | TResult (t, _) -> t
     | TOption t -> t
     | TScalar Usize -> TScalar Usize
     | _ ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"`?` applies to Result or Option"
            ~loc
            ~found:(Some (ty_to_string at, "expression"))
            ~hints:["`?` propagates Err/None automatically"] ()))
  | EFail (_, _) | EUnreachable _ | ETodo _ -> TUnit
  | ERef (a, _, _) ->
    let at = ty_of_val c a in
    TBorrow at
  | EDeref (a, _) ->
    (match ty_of_val c a with
     | TBorrow t -> t
     | other -> other)
  | EVed (es, _) ->
    if es = [] then TVec (TScalar I32)
    else begin
      let t0 = ty_of_val c (List.hd es) in
      List.iter
        (fun e ->
          let t = ty_of_val c ?expected:(Some t0) e in
          if t <> t0 then
            Error.raise_
              (Error.mk ~code:Error.e_type
                 ~msg:"heterogeneous Vec elements"
                 ~loc:(loc_of_expr e)
                 ~expected:(Some (ty_to_string t0, "first element"))
                 ~found:(Some (ty_to_string t, "subsequent element")) ~hints:[] ()))
        (List.tl es);
      TVec t0
    end
  | ETuple (es, _) -> TTuple (List.map (ty_of_val c) es)
  | EPow (a, b, _) ->
    let ta = ty_of_val c a and tb = ty_of_val c b in
    if is_numeric ta && is_numeric tb then ta
    else
      Error.raise_
        (Error.mk ~code:Error.e_type
           ~msg:"** expects numeric values"
           ~loc:(loc_of_expr e) ~hints:[] ())
  | EPipe (_, _, loc) ->
    Error.raise_
      (Error.mk ~code:Error.e_parse
         ~msg:"`|>` is only usable inside pipeline bodies"
         ~loc ~hints:["declare the composition : pipeline p : A -> B { a |> b }"] ())
  | EMatch (scrut, arms, loc) ->
    let st = ty_of_val c scrut in
    if arms = [] then
      Error.raise_
        (Error.mk ~code:Error.e_match
           ~msg:"match without arms"
           ~loc ~hints:["add at least one pattern"] ());
    let bound = ref [] in
    List.iter
      (fun (p, _, _) ->
        List.iter
          (fun (n, t) -> Hashtbl.add c.values n (KVal t); bound := n :: !bound)
          (pattern_binds st p))
      arms;
    let arm_tys =
      List.map
        (fun (_, body, _) -> ty_of_val c ?expected:expected body)
        arms
    in
    List.iter (fun n -> Hashtbl.remove c.values n) !bound;
    let t0 = List.hd arm_tys in
    List.iteri
      (fun i t ->
        if t <> t0 then
          Error.raise_
            (Error.mk ~code:Error.e_type
               ~msg:(Printf.sprintf "match arm %d : incompatible type" (i + 1))
               ~loc
               ~expected:(Some (ty_to_string t0, "first arm"))
               ~found:(Some (ty_to_string t, "current arm")) ~hints:[] ()))
      arm_tys;
    t0
  | EPanic (_, _) -> TScalar Bool
  | EUnit _ -> TUnit
  | ESum { body; var; lo; hi; _ } ->
    check_int_ish c lo "sum bound";
    check_int_ish c hi "sum bound";
    Hashtbl.add c.values var KIndex;
    let t = ty_of_val c ?expected:expected body in
    Hashtbl.remove c.values var;
    t
  | EFold { body; var; lo; hi; init; _ } ->
    check_int_ish c lo "fold bound";
    check_int_ish c hi "fold bound";
    Hashtbl.add c.values var KIndex;
    let tb = ty_of_val c body in
    let ti = ty_of_val c init in
    Hashtbl.remove c.values var;
    if tb <> ti then
      Error.raise_
        (Error.mk ~code:Error.e_type
           ~msg:"fold : body type incompatible with accumulator"
           ~loc:(loc_of_expr e)
           ~expected:(Some (ty_to_string ti, "accumulator"))
           ~found:(Some (ty_to_string tb, "body")) ~hints:[] ());
    ti
  | EUn (Not, a, _) ->
    (match ty_of_val c a with
     | TScalar Bool -> TScalar Bool
     | other ->
       Error.raise_
         (Error.mk ~code:Error.e_type
            ~msg:"`!` expects a bool"
            ~loc:(loc_of_expr e)
            ~found:(Some (ty_to_string other, "operand")) ~hints:[] ()))
  | EUn ((Neg | BitNot), a, _) -> ty_of_val c a
  | ECast (target, a, loc) ->
    let at = ty_of_val c a in
    if not (cast_ok at target) then
      err_conv ~loc ~from:(ty_to_string at) ~to_:(ty_to_string target) ();
    target
  | ETiles (_, _, _) -> TScalar I32
  | EBin (op, a, b, loc) ->
    (match op with
     | And | Or ->
       (match ty_of_val c a, ty_of_val c b with
        | TScalar Bool, TScalar Bool -> TScalar Bool
        | _ ->
          Error.raise_
            (Error.mk ~code:Error.e_type
               ~msg:(Printf.sprintf "`%s` expects two bools" (binop_to_string op))
               ~loc ~hints:[] ()))
     | Eq | Ne ->
       let ta = ty_of_val c a and tb = ty_of_val c b in
       if ta <> tb && not (is_numeric ta && is_numeric tb) then
         Error.raise_
           (Error.mk ~code:Error.e_type
              ~msg:(Printf.sprintf "comparison of incompatible types (%s vs %s)"
                      (ty_to_string ta) (ty_to_string tb))
              ~loc ~hints:[] ());
       TScalar Bool
     | Add when ty_of_val c a = TString && ty_of_val c b = TString -> TString
     | _ ->
       let ta = ty_of_val c a and tb = ty_of_val c b in
       if is_numeric ta && is_numeric tb then
         (match as_scalar ta, as_scalar tb with
          | Some sa, Some sb -> TScalar (result_scalar sa sb)
          | _ -> ta)
       else
         Error.raise_
           (Error.mk ~code:Error.e_type
              ~msg:(Printf.sprintf "`%s` expects numeric values"
                      (binop_to_string op))
              ~loc
              ~expected:(Some (ty_to_string ta, "left operand"))
              ~found:(Some (ty_to_string tb, "right operand")) ~hints:[] ()))

  | EClosure (_, _) -> TScalar I32
  | EStringify (_, _) -> TScalar I32
  | ESchedPipe (_, _, _, _) | ESchedDefault (_, _) | ESchedComb (_, _, _, _) -> TSched

(* extended `as` conversions Phase 2 : numeric types among themselves,
   String <-> i32/f32, char/bool to String *)
and cast_ok (from : t) (target : t) : bool =
  match from, target with
  | TScalar _, TScalar s when scalar_class s <> `Bool -> true
  | TScalar Bool, TString -> true
  | TString, TScalar (I32 | F32 | F64) -> true
  | TScalar (I32 | F32 | F64), TString -> true
  | TChar, TString -> true
  | TString, TScalar _ -> true
  | TScalar s, TString when scalar_class s <> `Bool -> true
  | _ -> false

(* bindings of a pattern : (name, type) *)
and pattern_binds (scrut : t) (p : pattern) : (string * t) list =
  match p, scrut with
  | PBind (x, _), t -> [ (x, t) ]
  | PWild _, _ -> []
  | PUnit _, _ -> []
  | PLit _, _ -> []
  | PNone _, _ -> []
  | POk (inner, _), TResult (a, _) -> pattern_binds a inner
  | PErr (inner, _), TResult (_, e2) -> pattern_binds e2 inner
  | PSome (inner, _), TOption t -> pattern_binds t inner
  | PTuple (ps, _), TTuple ts ->
    List.concat (List.map2 pattern_binds ts ps)
  | _, _ -> []

(* type of a block : value of the last statement-expression *)
and block_ty c ret expected (stmts : stmt list) : t option =
  match List.rev stmts with
  | [] -> None
  | last :: _ ->
    (match last with
     | SExpr (e, _) -> Some (ty_of_val c ?expected e)
     | SIf (cond, a, b, loc) ->
       let (s, _) = ty_of_expr c cond in
       if s <> Bool then
         type_error ~loc ~msg:"condition of an if must be bool"
           ~found:(Some (ty_to_string (TScalar s), "condition")) ~hints:[] ();
       let ta = block_ty c ret expected a in
       let tb = block_ty c ret expected b in
       (match ta, tb with
        | Some x, Some y when x <> y ->
          type_error ~loc ~msg:"if branches have incompatible types"
            ~expected:(Some (ty_to_string x, "then branch"))
            ~found:(Some (ty_to_string y, "else branch")) ~hints:[] ()
        | Some x, None | None, Some x ->
          type_error ~loc ~msg:"if-expression : one branch produces no value"
            ~expected:(Some (ty_to_string x, "value-producing branch"))
            ~hints:["end both branches with an expression"] ()
        | Some x, Some _ -> Some x
        | None, None -> None)
     | SMatch (_, arms, loc) ->
       let arm_tys = List.map (fun (_, b, _) -> block_ty c ret expected b) arms in
       (match List.filter_map (fun x -> x) arm_tys with
        | [] -> None
        | t0 :: rest ->
          List.iter
            (fun x ->
              if x <> t0 then
                type_error ~loc ~msg:"match arms have incompatible types"
                  ~expected:(Some (ty_to_string t0, "first arm"))
                  ~found:(Some (ty_to_string x, "current arm")) ~hints:[] ())
            rest;
          Some t0)
     | _ -> None)

(* checks a statement inside a fn body *)
and check_val_stmt c ret (expected : t option) (s : stmt) : unit =
  match s with
  | SUnsafe (bl, _) -> List.iter (check_val_stmt c ret None) bl
  | SOut (_, _, loc) ->
    Error.raise_
      (Error.mk ~code:Error.e_type
         ~msg:"`out` only exists in kernels" ~loc
         ~hints:["move the computation into a kernel"] ())
  | SLet (name, mut, e, loc) ->
    if Hashtbl.mem c.values name then
      Error.raise_
        (Error.mk ~code:Error.e_parse
           ~msg:(Printf.sprintf "redefinition of `%s`" name)
           ~loc ~hints:[Printf.sprintf "`%s` is already bound in this scope" name] ());
    let t = ty_of_val c ?expected e in
    Hashtbl.replace c.values name (if mut then KMut t else KVal t)
  | SAssign (name, e, loc) ->
    let _t = ty_of_val c ?expected e in
    (match Hashtbl.find_opt c.values name with
     | Some (KMut _) -> ()
     | Some (KVal old) ->
       Error.raise_
         (Error.mk ~code:Error.e_own_1
            ~msg:(Printf.sprintf "`%s` is not mutable" name)
            ~loc
            ~expected:(Some (Printf.sprintf "let mut %s : %s" name (ty_to_string old),
                             "mutable declaration"))
            ~hints:[Printf.sprintf "declare with `let mut %s`" name] ())
     | Some _ ->
       Error.raise_
         (Error.mk ~code:Error.e_own_1
            ~msg:(Printf.sprintf "`%s` is not mutable" name) ~loc ~hints:[] ())
     | None ->
       Error.raise_
         (Error.mk ~code:Error.e_parse
            ~msg:(Printf.sprintf "unknown variable `%s`" name) ~loc ~hints:[] ()))
  | SIf (cond, a, b, loc) ->
    let (s, _) = ty_of_expr c cond in
    if s <> Bool then
      type_error ~loc ~msg:"condition of the if must be bool" ~hints:[] ();
    (* scope hygiene : branches share the outer scope *)
    let snap = Hashtbl.to_seq c.values |> List.of_seq in
    List.iter (check_val_stmt c ret expected) a;
    Hashtbl.reset c.values;
    List.iter (fun (k, v) -> Hashtbl.replace c.values k v) snap;
    List.iter (check_val_stmt c ret expected) b;
    Hashtbl.reset c.values;
    List.iter (fun (k, v) -> Hashtbl.replace c.values k v) snap
  | SWhile (cond, body, loc) ->
    let (s, _) = ty_of_expr c cond in
    if s <> Bool then
      type_error ~loc ~msg:"condition of the while must be bool" ~hints:[] ();
    List.iter (check_val_stmt c ret expected) body
  | SLoop (body, _) -> List.iter (check_val_stmt c ret expected) body
  | SBreak _ | SContinue _ -> ()
  | SForIn (x, col, body, loc) ->
    let ct = ty_of_val c col in
    let elem = match ct with TVec u -> u | other ->
      Error.raise_
        (Error.mk ~code:Error.e_type
           ~msg:"for-in expects a Vec"
           ~loc
           ~found:(Some (ty_to_string other, "collection"))
           ~hints:["for x in vec { ... } iterates the elements"] () )
    in
    Hashtbl.add c.values x (KVal elem);
    List.iter (check_val_stmt c ret expected) body;
    Hashtbl.remove c.values x
  | SMatch (_, arms, _) ->
    List.iter (fun (_, body, _) ->
        List.iter (check_val_stmt c ret expected) body) arms
  | SHandle { harms = _; hin; _ } | SSchedHandle { hin; _ } ->
    List.iter (check_val_stmt c ret expected) hin
  | SExpr (e, _) -> ignore (ty_of_val c ?expected e)
  | SConst (name, e, _) ->
    let t = ty_of_val c e in
    Hashtbl.replace c.values name (KVal t)
  | SReturn (e, loc) ->
    (match ret with
     | None ->
       if e <> None then
         Error.raise_
           (Error.mk ~code:Error.e_type
              ~msg:"return with a value in a fn without return" ~loc ~hints:[] ())
     | Some rt ->
       (match e with
        | Some ex ->
          let t = ty_of_val c ?expected:(Some rt) ex in
          if t <> rt then
            Error.raise_
              (Error.mk ~code:Error.e_type5
                 ~msg:"return : type incompatible with the signature"
                 ~loc
                 ~expected:(Some (ty_to_string rt, "declared return type"))
                 ~found:(Some (ty_to_string t, "returned expression"))
                 ~hints:[Printf.sprintf "convert : `expr as %s` or fix the \
                         return type of the fn" (ty_to_string rt)] ())
        | None ->
          type_error ~loc ~msg:"return without a value in a fn with a return"
            ~expected:(Some (ty_to_string rt, "return type")) ~hints:[] ()))

let check_kernel (k : kernel) (kernels : (string, kernel) Hashtbl.t)
    (pipelines : (string, pipeline) Hashtbl.t)
    (fns : (string, fn) Hashtbl.t) =
  let c = {
    values = Hashtbl.create 16;
    kernels;
    pipelines;
    fns;
    structs = Hashtbl.create 8;
    effects = Hashtbl.create 8;
    methods = Hashtbl.create 16;
    dispatch = Hashtbl.create 16;
    getfield = Hashtbl.create 16;
    in_kernel = true;
    kname = k.kname;
  } in
  List.iter
    (fun (pn, pt, _) ->
      match pt with
      | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
        Hashtbl.replace c.values pn (KTensor t)
      | TScalar s | TBorrow (TScalar s) | TOwned (TScalar s) ->
        Hashtbl.replace c.values pn (KScalar s)
      | TUnit -> Hashtbl.replace c.values pn (KScalar Bool)
      | _ -> ())
    k.kparams;
  List.iter (fun w -> Hashtbl.replace c.values w KNat) k.kwhere;
  let ret_elem =
    match k.kret with
    | TTensor { elem; _ } | TBorrow (TTensor { elem; _ })
    | TOwned (TTensor { elem; _ }) -> elem
    | TScalar s -> s
    | _ -> Bool
  in
  List.iter
    (fun s ->
      match s with
      | SOut (idxs, e, loc) ->
        List.iter
          (fun i ->
            match i with
            | IVar x -> if not (Hashtbl.mem c.values x) then Hashtbl.add c.values x KIndex
            | _ -> ())
          idxs;
        let (s_ty, _o) = ty_of_expr c ?expected:(Some ret_elem) e in
        (match e with
         | EPanic _ -> ()
         | _ -> store_compatible ~loc ret_elem s_ty)
      | SLet (name, _, e, loc) ->
        if Hashtbl.mem c.values name then
          Error.raise_
            (Error.mk ~code:Error.e_parse
               ~msg:(Printf.sprintf "redefinition of `%s`" name)
               ~loc ~hints:[] ());
        let (_, _) = ty_of_expr c e in
        let kind =
          match e with
          | ECall (kn, _, _) ->
            (match Hashtbl.find_opt c.kernels kn with
             | Some k2 ->
               (match k2.kret with
                | TTensor t -> KTensor t
                | _ -> KScalar I32)
             | None -> KScalar I32)
          | _ ->
            let (s2, _) = ty_of_expr c e in
            KScalar s2
        in
        Hashtbl.replace c.values name kind
      | SExpr (e, _) -> ignore (ty_of_expr c e)
      | SIf (cond, a, b, loc) ->
        let (s, _) = ty_of_expr c cond in
        if s <> Bool then
          err_type ~loc ~op:"if"
            ~expected:(Some ("bool", "condition"))
            ~found:(Some (scalar_to_string s, "condition"))
            ~hints:["the condition of an if must be bool"] ();
        List.iter (fun x -> check_val_stmt c None None x) a;
        List.iter (fun x -> check_val_stmt c None None x) b
      | other -> check_val_stmt c None None other)
    k.kbody

let check_fn (f : fn) (env_kernels : (string, kernel) Hashtbl.t)
    (pipelines : (string, pipeline) Hashtbl.t)
    (fns : (string, fn) Hashtbl.t)
    (structs : (string, struct_decl) Hashtbl.t)
    (effects : (string, effect_decl) Hashtbl.t)
    (methods : (string * string, string * trait_method) Hashtbl.t) =
  let c = {
    values = Hashtbl.create 16;
    kernels = env_kernels;
    pipelines;
    fns;
    structs;
    effects;
    methods;
    dispatch = Hashtbl.create 16;
    getfield = Hashtbl.create 16;
    in_kernel = false;
    kname = f.fname;
  } in
  List.iter
    (fun (pn, pt, mut, _) ->
      Hashtbl.replace c.values pn (if mut then KMut pt else KVal pt))
    f.fparams;
  let expected = f.fret in
  List.iter (check_val_stmt c expected expected) f.fbody

let run (env : Resolve.env) : unit =
  Hashtbl.iter (fun _ k -> check_kernel k env.kernels env.pipelines env.fns)
    env.kernels;
  Hashtbl.iter
    (fun _ f ->
      check_fn f env.kernels env.pipelines env.fns env.structs env.effects
        env.method_map)
    env.fns
