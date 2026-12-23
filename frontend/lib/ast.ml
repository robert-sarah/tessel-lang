(* AST of the Tessel language — Phase 2.
   Phase 1 : kernels, schedules, tensors, ownership.
   Phase 2 adds : String, Vec, Option, Result, char, mut, tuples,
   arrays, pipelines, struct/enum (minimal), match, while/loop/for,
   |>, ?, fold/min/max, bitwise operators, **, extended effects. *)

type scalar =
  | F32
  | F64
  | I32
  | U32
  | U8
  | Bool
  | Nat    (* dimensions only *)
  | Usize
  | Ptr    (* raw pointer Phase 4 *)

type dim =
  | DVar of string   (* M, K, N, H, W ... declared in where *)
  | DLit of int      (* 3, 32, 1024 ... *)

type tensor = { elem : scalar; dims : dim list }

type t =
  | TScalar of scalar
  | TTensor of tensor
  | TBorrow of t      (* read-only *)
  | TOwned of t       (* transfer *)
  | TMut of t         (* mut T : explicit mutation *)
  | TString
  | TChar
  | TVec of t
  | TOption of t
  | TResult of t * t
  | TTuple of t list
  | TArray of t * int
  | TNamed of string  (* declared struct/enum *)
  | TUnit
  | THashMap of t * t      (* Phase 3 *)
  | TBTreeMap of t * t
  | THashSet of t
  | TBTreeSet of t
  | TVecDeque of t
  | TPath
  | TDuration
  | TInstant
  | TChannel of t
  | TSched                 (* schedule value (CPU {...} / GPU {...}) *)
  | TApp of string * t list (* named non-specialized generic *)

type loc = {
  file : string;
  line : int;
  col : int;
  end_line : int;
  end_col : int;
}

type binop =
  | Add | Sub | Mul | Div | Mod
  | Eq | Ne | Lt | Le | Gt | Ge
  | And | Or
  | BitAnd | BitOr | BitXor | Shl | Shr

type unop = Not | Neg | BitNot

type lit =
  | LInt of int
  | LFloat of float
  | LBool of bool
  | LChar of char

(* tensor access index : i, 0, i-1, i+1 *)
and idx =
  | IVar of string
  | ILit of int
  | IBin of binop * idx * idx

(* match pattern : Ok(v), Err(e), Some(x), None, literals, _ *)
and pattern =
  | PBind of string * loc
  | PWild of loc
  | PUnit of loc
  | PLit of lit * loc
  | POk of pattern * loc
  | PErr of pattern * loc
  | PSome of pattern * loc
  | PNone of loc
  | PTuple of pattern list * loc

type expr =
  | ELit of lit * loc
  | EString of string * loc
  | EVar of string * loc
  | EIndex of string * idx list * loc
  | EBin of binop * expr * expr * loc
  | EPow of expr * expr * loc          (* ** *)
  | EUn of unop * expr * loc
  | ESum of { body : expr; var : string; lo : expr; hi : expr; eloc : loc }
  | ECall of string * expr list * loc
  | EMethod of expr * string * expr list * loc   (* recv.m(args) *)
  | ECast of t * expr * loc            (* x as f32 / String as i32 (extended) *)
  | EPanic of expr * loc
  | ETiles of expr * expr * loc
  | EOk of expr * loc
  | EErr of expr * loc
  | ESome of expr * loc
  | ENone of loc
  | EQuestion of expr * loc            (* e? : propagation *)
  | EFail of expr * loc                (* fail(err) *)
  | EUnreachable of loc
  | ETodo of loc
  | EMatch of expr * (pattern * expr * loc) list * loc
  | EPipe of expr * expr * loc         (* a |> b : pipeline composition *)
  | EVed of expr list * loc
  | EClosure of expr * loc
  | EStringify of expr * loc            (* [a, b, c] : Vec/array literal *)
  | ETuple of expr list * loc
  | ERef of expr * bool * loc          (* &x / &mut x *)
  | EDeref of expr * loc
  | EStructLit of string * (string * expr) list * loc  (* Circle { radius: 5.0 } *)
  | EField of expr * string * loc      (* recv.field (without parentheses) *)
  | EGetField of string * string * expr * loc  (* resolved : struct, field, recv *)
  | EUnit of loc                        (* () *)
  | ESched of string * (string * expr) list * loc      (* CPU { tile: (32,32) } *)
  | ESchedPipe of expr * string * expr list * loc      (* s |> with_vectorize(16) *)
  | ESchedDefault of string * loc                      (* CPU.default() *)
  | ESchedComb of string * expr * expr * loc           (* compose / fallback *)
  | EOpCall of string * string * expr list * loc       (* Effect::op(args) *)
  | EFold of { body : expr; var : string; lo : expr; hi : expr; init : expr; op : string; eloc : loc }

type stmt =
  | SOut of idx list * expr * loc
  | SLet of string * bool * expr * loc        (* let x = ... / let mut x = ... *)
  | SAssign of string * expr * loc            (* x = ... (x must be mut) *)
  | SIf of expr * stmt list * stmt list * loc
  | SWhile of expr * stmt list * loc
  | SLoop of stmt list * loc
  | SBreak of loc
  | SContinue of loc
  | SForIn of string * expr * stmt list * loc (* for p in parts { ... } *)
  | SMatch of expr * (pattern * stmt list * loc) list * loc
  | SExpr of expr * loc                       (* statement-expression (println ...) *)
  | SConst of string * expr * loc
  | SHandle of { harms : (string * string list * stmt list) list; hin : stmt list; hloc : loc }
  | SSchedHandle of { hscrut : expr; hsched : expr; hin : stmt list; hloc : loc }
  | SReturn of expr option * loc
  | SUnsafe of stmt list * loc

type eff = Pure | Panic | IO | Alloc | FS | Random | Timeout | Fail | Custom of string

type order = RowMajor | ColumnMajor
type boundary = Clamp | ZeroPad

type tile_val =
  | TLit of int list        (* (32, 32) *)
  | TRef of string          (* T32, declared by `tile T32 = (32, 32)` *)

type sched_field =
  | FTile of tile_val * loc
  | FOrder of order * loc
  | FVectorize of int * loc
  | FParallelize of bool * loc       (* true = threads, false = none *)
  | FTarget of string * loc
  | FBoundary of boundary * loc
  | FShared of bool * loc           (* Phase 3 GPU *)

(* Phase 5 R2 : performance promise in the type *)
type perf_promise = {
  pv : float;                (* promised value *)
  punit : string;            (* GFLOPS | GB/s | ms *)
  ptarget : string list;     (* (CPU, x86_64, AVX2) *)
  pcond : string option;     (* where cpu.has_avx2 *)
}

type kernel = {
  kname : string;
  kparams : (string * t * loc) list;
  kwhere : string list;
  kret : t;
  keffects : eff list;
  kbody : stmt list;
  kperf : perf_promise list;
  kloc : loc;
}

type schedule = {
  sname : string;
  sfields : sched_field list;
  sloc : loc;
}

(* pipeline edge_detect : Tensor<u8,[H,W,3]> -> Tensor<f32,[H,W]> { a |> b |> c } *)
type pipeline = {
  pname : string;
  pinput : t;
  poutput : t;
  pwhere : string list;
  pstages : string list;
  ploc : loc;
}

(* struct / enum minimal Phase 2 *)
type struct_field = { sfname : string; sfty : t; sfloc : loc }
type struct_decl = { sdname : string; sfields : struct_field list; sdloc : loc }
type enum_variant = string
type enum_decl = { edname : string; evariants : enum_variant list; edloc : loc }

type macro_decl = {
  mn_name : string;
  mn_params : string list;
  mn_body : stmt list;
  mnloc : loc;
}

type fn = {
  fname : string;
  fparams : (string * t * bool * loc) list;   (* name, type, mut, loc *)
  fret : t option;
  feffects : eff list;
  fbody : stmt list;
  fpub : bool;
  fcomptime : bool;                                (* pub fn (Phase 3) *)
  fgenerics : (string * string list) list;    (* T -> [Shape] (bounds) *)
  floc : loc;
}

type tile_decl = { tname : string; tdims : int list; tloc : loc }
type const_decl = { cname : string; cty : t option; ccomptime : bool; cvalue : expr; cloc : loc }
type type_alias = { aname : string; aty : t; aloc : loc }

type trait_method = {
  tmname : string;
  tmparams : (string * t) list;   (* (&)self, others *)
  tmret : t option;
  tmbody : stmt list option;      (* None = abstract declaration *)
  tmloc : loc;
}

type trait_decl = {
  trname : string;
  trmethods : trait_method list;
  trloc : loc;
}

type impl_decl = {
  imtrait : string;      (* implemented trait *)
  imfor : string;        (* target type *)
  immethods : trait_method list;
  imloc : loc;
}

type effect_op = {
  eoname : string;
  eoparams : (string * t) list;
  eoret : t;
  eoloc : loc;
}

type effect_decl = {
  efname : string;
  efops : effect_op list;
  efloc : loc;
}



(* --- attributes #[...] (Phase 4 §1.9) ------------------------------------ *)

type attr_arg =
  | ArgId of string                    (* inline(always), inline(never) *)
  | ArgStr of string                   (* deprecated("msg") *)
  | ArgKV of string * string           (* cfg(target_os = "linux") *)

type attr = {
  aname : string;
  aargs : attr_arg list option;
  aloc : loc;
}

(* table filled by the parser (attributes are consumed : they are
   NOT emitted in the IR) ; key = name of the decorated fn/struct *)
let attr_table : (string, attr list) Hashtbl.t = Hashtbl.create 16

let declare_attrs (attrs : attr list) (name : string) : unit =
  Hashtbl.replace attr_table name attrs

let attrs_of (name : string) : attr list option =
  Hashtbl.find_opt attr_table name

(* --- utilities ------------------------------------------------------- *)

let loc_of (p1 : Lexing.position) (p2 : Lexing.position) : loc =
  {
    file = p1.Lexing.pos_fname;
    line = p1.Lexing.pos_lnum;
    col = p1.Lexing.pos_cnum - p1.Lexing.pos_bol + 1;
    end_line = p2.Lexing.pos_lnum;
    end_col = p2.Lexing.pos_cnum - p2.Lexing.pos_bol + 1;
  }

let scalar_to_string = function
  | F32 -> "f32" | F64 -> "f64" | I32 -> "i32" | U32 -> "u32"
  | U8 -> "u8" | Bool -> "bool" | Nat -> "Nat" | Usize -> "usize" | Ptr -> "ptr"

let dim_to_string = function DVar s -> s | DLit n -> string_of_int n

let dims_to_string dims =
  "[" ^ String.concat ", " (List.map dim_to_string dims) ^ "]"

let rec ty_to_string = function
  | TScalar s -> scalar_to_string s
  | TTensor { elem; dims } ->
    Printf.sprintf "Tensor<%s, %s>" (scalar_to_string elem) (dims_to_string dims)
  | TBorrow t -> "borrow " ^ ty_to_string t
  | TOwned t -> "owned " ^ ty_to_string t
  | TMut t -> "mut " ^ ty_to_string t
  | TString -> "String"
  | TChar -> "char"
  | TVec t -> Printf.sprintf "Vec<%s>" (ty_to_string t)
  | TOption t -> Printf.sprintf "Option<%s>" (ty_to_string t)
  | TResult (a, b) -> Printf.sprintf "Result<%s, %s>" (ty_to_string a) (ty_to_string b)
  | TTuple ts -> "(" ^ String.concat ", " (List.map ty_to_string ts) ^ ")"
  | TArray (t, n) -> Printf.sprintf "[%s; %d]" (ty_to_string t) n
  | TNamed s -> s
  | TUnit -> "()"
  | THashMap (k, v) -> Printf.sprintf "HashMap<%s, %s>" (ty_to_string k) (ty_to_string v)
  | TBTreeMap (k, v) -> Printf.sprintf "BTreeMap<%s, %s>" (ty_to_string k) (ty_to_string v)
  | THashSet t -> Printf.sprintf "HashSet<%s>" (ty_to_string t)
  | TBTreeSet t -> Printf.sprintf "BTreeSet<%s>" (ty_to_string t)
  | TVecDeque t -> Printf.sprintf "VecDeque<%s>" (ty_to_string t)
  | TPath -> "Path"
  | TDuration -> "Duration"
  | TInstant -> "Instant"
  | TChannel t -> Printf.sprintf "Channel<%s>" (ty_to_string t)
  | TSched -> "Schedule"
  | TApp (n, args) ->
    Printf.sprintf "%s<%s>" n
      (String.concat ", " (List.map ty_to_string args))

let rec idx_to_string = function
  | IVar s -> s
  | ILit n -> string_of_int n
  | IBin (op, a, b) ->
    let op_s = match op with
      | Add -> "+" | Sub -> "-" | _ -> "?" in
    Printf.sprintf "(%s %s %s)" (idx_to_string a) op_s (idx_to_string b)

let idxs_to_string idxs =
  String.concat ", " (List.map idx_to_string idxs)

let binop_to_string = function
  | Add -> "+" | Sub -> "-" | Mul -> "*" | Div -> "/" | Mod -> "%"
  | Eq -> "==" | Ne -> "!=" | Lt -> "<" | Le -> "<=" | Gt -> ">" | Ge -> ">="
  | And -> "&&" | Or -> "||"
  | BitAnd -> "&" | BitOr -> "|" | BitXor -> "^"
  | Shl -> "<<" | Shr -> ">>"

let unop_to_string = function Not -> "!" | Neg -> "-" | BitNot -> "~"

(* Type name for error messages : "a : Tensor<f32, [3, 4]>" *)
let describe_value name ty = Printf.sprintf "`%s` : %s" name (ty_to_string ty)



type item =
  | KItem of kernel
  | SItem of schedule
  | FItem of fn
  | TItem of tile_decl
  | PItem of pipeline
  | StItem of struct_decl
  | EItem of enum_decl
  | CItem of const_decl
  | MnItem of macro_decl
  | AItem of type_alias
  | TrItem of trait_decl       (* Phase 3 *)
  | ImItem of impl_decl
  | MItem of mod_decl
  | EfItem of effect_decl
  | UItem of string list * string * loc   (* use path::item *)
  | IItem of string * string * loc  (* import "./x.tes" (as alias) : path, alias ("" if absent) *)

and mod_decl = {
  mdname : string;
  mditems : item list;   (* pub/private fns, sub-mods *)
  mdloc : loc;
}



type program = { items : item list }
(* registry of async fns, filled by the parser (action of the
   async fn non-terminal) and read by Phase3_lower. Placed in Ast (a leaf
   module already referenced by the parser) to avoid the module cycle
   Parser -> Phase3_lower -> Resolve -> Parse_driver -> Parser. *)
let async_fns : (string, unit) Hashtbl.t = Hashtbl.create 8

let register_async (name : string) : unit = Hashtbl.replace async_fns name ()
