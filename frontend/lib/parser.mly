%{
open Ast
(* loc built from the Menhir positions ; the filename comes
   of Lexer.current_file, set by the driver before tokenisation. *)
(* generic std collections -> Phase 3 types *)
(* use path::item -> UItem *)
let use_item_of name loc =
  match String.rindex_opt name ':' with
  | Some i when i > 0 && name.[i - 1] = ':' && i + 1 < String.length name ->
    let path = String.sub name 0 (i - 1) in
    let item = String.sub name (i + 1) (String.length name - i - 1) in
    Ast.UItem ([ path ], item, loc)
  | _ -> Ast.UItem ([], name, loc)

let named_generic name args =
  match name, args with
  | "HashMap", [ k; v ] -> THashMap (k, v)
  | "BTreeMap", [ k; v ] -> TBTreeMap (k, v)
  | "HashSet", [ t ] -> THashSet t
  | "BTreeSet", [ t ] -> TBTreeSet t
  | "VecDeque", [ t ] -> TVecDeque t
  | "Channel", [ t ] -> TChannel t
  | "Path", [] -> TPath
  | "Duration", [] -> TDuration
  | "Instant", [] -> TInstant
  | n, args -> TApp (n, args)

let loc (p1 : Lexing.position) (p2 : Lexing.position) : loc = Ast.loc_of p1 p2
%}

%token <int> INT
%token <float> FLOAT
%token <string> STRING
%token <string> IDENT
%token KERNEL SCHEDULE FN MAIN LET IMPORT TILE WHERE BORROW OWNED
%token OUT SUM FOR IN IF ELSE TRUE FALSE PANIC AS TILES
%token CPU THREADS NONE_ ROW_MAJOR COLUMN_MAJOR CLAMP ZERO_PAD
%token TARGET ORDER VECTORIZE PARALLELIZE BOUNDARY SHARED
%token NAT F32 F64 I32 U32 U8 BOOL USIZE TENSOR
%token ARROW ASSIGN COLON COMMA SEMI DOTDOT DOT
%token LPAREN RPAREN LBRACKET RBRACKET LBRACE RBRACE
%token LT GT PLUS MINUS STAR SLASH PERCENT
%token EQ NEQ LE GE ANDAND OROR BANG
%token EOF
%token MUT STRUCT ENUM PIPELINE MATCH WHILE LOOP BREAK CONTINUE RETURN
%token CONST_ TYPE_
%token OK ERR SOME NONE_KW FAIL_ UNREACHABLE TODO
%token STRING_T VEC OPTION RESULT CHAR_T
%token EFF_PURE EFF_PANIC EFF_IO EFF_ALLOC EFF_FS EFF_RANDOM EFF_TIMEOUT
%token <char> CHAR
%token AMP BAR CARET TILDE QUESTION SHL SHR STARSTAR FATARROW PIPE_GT COLONCOLON
%token COMPTIME MACRO UNSAFE AS_ STRINGIFY_PAREN
%token ASYNC AWAIT
%token PERF GFLOPS_T GBPS MS_T COMPOSE FALLBACK_
%token <string> ATTR
%token HASH
%token TRAIT IMPL MOD_ PUB EFFECT HANDLE RESUME ABORT_ USE SELF WITH GPU SPIRV METAL

%left OROR
%left ANDAND
%left EQ NEQ
%left LT LE GT GE
%left PLUS MINUS
%nonassoc ASSIGN
%left STAR SLASH PERCENT
%nonassoc UMINUS
%right STARSTAR
%left BAR
%left CARET
%nonassoc LOWER_THAN_LT
%left AMP
%left SHL SHR
%right SEMI

%start <Ast.program> program
%type <Ast.item> item
%type <Ast.item> use_decl
%type <Ast.expr> expr
%type <Ast.stmt> stmt
%type <Ast.fn> fn_def
%type <Ast.type_alias> type_alias
%type <(string * string list) list> generic_params
%type <Ast.t> ty
%type <Ast.pattern> pattern

%%

program:
  | item* EOF
      { { items = $1 } }

item:
  | kernel_def      { KItem $1 }
  | schedule_def    { SItem $1 }
  | attrs fn_def
      (* attributes #[...] : consumed by the parser (declared in Ast.attr_table),
         never emitted in the tir *)
      { Ast.declare_attrs $1 $2.fname; FItem $2 }
  | attrs struct_def
      { Ast.declare_attrs $1 $2.sdname; StItem $2 }
  | fn_def          { FItem $1 }
  | tile_decl       { TItem $1 }
  | pipeline_def    { PItem $1 }
  | struct_def      { StItem $1 }
  | trait_def       { TrItem $1 }
  | impl_def        { ImItem $1 }
  | mod_def         { MItem $1 }
  | effect_def      { EfItem $1 }
  | PUB fn_def      { FItem { $2 with fpub = true } }
  | use_decl        { $1 }
  | enum_def        { EItem $1 }
  | const_decl      { CItem $1 }
  | MACRO IDENT LPAREN separated_list(COMMA, IDENT) RPAREN LBRACE stmts RBRACE
      { MnItem { mn_name = $2; mn_params = $4; mn_body = $7;
                 mnloc = loc $startpos $endpos } }
  | COMPTIME fn_def
      { FItem { $2 with fcomptime = true } }
  | UNSAFE fn_def
      { FItem $2 }
  | ASYNC fn_def
      (* async fn : compiled like an ordinary fn ; registered for
         await/E-ASYNC-003 + wrapper __async_task_<f> (task registry) *)
      { Ast.register_async $2.fname; FItem $2 }
  | COMPTIME const_decl
      { CItem { $2 with ccomptime = true } }
  | type_alias      { AItem $1 }
  | IMPORT STRING AS IDENT SEMI?
      { IItem ($2, $4, loc $startpos $endpos) }
  | IMPORT STRING SEMI?
      { IItem ($2, "", loc $startpos $endpos) }

(* ---- attributs #[...] (Phase 4 §1.9) ------------------------------------- *)

attrs:
  | attr                     { [ $1 ] }
  | attrs attr               { $1 @ [ $2 ] }

attr:
  | HASH LBRACKET IDENT RBRACKET
      { { aname = $3; aargs = None; aloc = loc $startpos $endpos } }
  | HASH LBRACKET IDENT LPAREN attr_args RPAREN RBRACKET
      { { aname = $3; aargs = Some $5; aloc = loc $startpos $endpos } }

attr_args:
  | attr_arg                  { [ $1 ] }
  | attr_args COMMA attr_arg  { $1 @ [ $3 ] }

attr_arg:
  | IDENT                 { ArgId $1 }
  | STRING                { ArgStr $1 }
  | IDENT ASSIGN STRING   { ArgKV ($1, $3) }


trait_def:
  | TRAIT IDENT LBRACE trait_methods RBRACE
      { { trname = $2; trmethods = $4; trloc = loc $startpos $endpos } }

trait_methods:
  | /* vide */                     { [] }
  | trait_methods trait_method     { $1 @ [ $2 ] }

trait_method:
  | FN IDENT LPAREN param_list RPAREN ret_ty
      { { tmname = $2; tmparams = List.map (fun (n, t, _) -> (n, t)) $4;
          tmret = (match $6 with TOwned TUnit -> None | TOwned u -> Some u | u -> Some u);
          tmbody = None; tmloc = loc $startpos $endpos } }
  | FN IDENT LPAREN param_list RPAREN ret_ty block
      { { tmname = $2; tmparams = List.map (fun (n, t, _) -> (n, t)) $4;
          tmret = (match $6 with TOwned TUnit -> None | u -> Some u);
          tmbody = Some $7; tmloc = loc $startpos $endpos } }

impl_def:
  | IMPL IDENT FOR IDENT LBRACE trait_methods RBRACE
      { { imtrait = $2; imfor = $4; immethods = $6; imloc = loc $startpos $endpos } }

mod_def:
  | MOD_ IDENT LBRACE mod_items RBRACE
      { { mdname = $2; mditems = $4; mdloc = loc $startpos $endpos } }

mod_items:
  | /* vide */        { [] }
  | mod_items mod_item { $1 @ [ $2 ] }

mod_item:
  | fn_def        { FItem $1 }
  | PUB fn_def    { FItem { $2 with fpub = true } }
  | mod_def       { MItem $1 }
  | struct_def    { StItem $1 }

effect_def:
  | EFFECT IDENT LBRACE effect_ops RBRACE
      { { efname = $2; efops = $4; efloc = loc $startpos $endpos } }

effect_ops:
  | effect_op                    { [ $1 ] }
  | effect_ops effect_op         { $1 @ [ $2 ] }

effect_op:
  | FN IDENT LPAREN param_list RPAREN ARROW ty
      { { eoname = $2; eoparams = List.map (fun (n, t, _) -> (n, t)) $4;
          eoret = $7; eoloc = loc $startpos $endpos } }

use_decl:
  | USE call_name { use_item_of $2 (loc $startpos $endpos) }

(* ---- Phase 2 : pipelines, struct, enum, const, type ---------------------- *)

pipeline_def:
  | PIPELINE IDENT COLON ty ARROW ty where_opt
    LBRACE separated_nonempty_list(PIPE_GT, IDENT) RBRACE
      { { pname = $2; pinput = $4; poutput = $6; pwhere = $7;
          pstages = $9; ploc = loc $startpos $endpos } }

struct_def:
  | STRUCT IDENT LBRACE struct_fields RBRACE
      { { sdname = $2; sfields = $4; sdloc = loc $startpos $endpos } }

struct_fields:
  | /* vide */                          { [] }
  | struct_fields struct_field COMMA?   { $1 @ [ $2 ] }

struct_field:
  | IDENT COLON ty { { sfname = $1; sfty = $3; sfloc = loc $startpos $endpos } }

enum_def:
  | ENUM IDENT LBRACE separated_list(COMMA, IDENT) RBRACE
      { { edname = $2; evariants = $4; edloc = loc $startpos $endpos } }

const_decl:
  | CONST_ IDENT COLON ty ASSIGN COMPTIME expr
      { { cname = $2; cty = Some $4; ccomptime = true; cvalue = $7; cloc = loc $startpos $endpos } }
  | CONST_ IDENT COLON ty ASSIGN expr { { cname = $2; cty = Some $4; ccomptime = false; cvalue = $6; cloc = loc $startpos $endpos } }
  | CONST_ IDENT ASSIGN expr          { { cname = $2; cty = None; ccomptime = false; cvalue = $4; cloc = loc $startpos $endpos } }

type_alias:
  | TYPE_ IDENT ASSIGN ty { { aname = $2; aty = $4; aloc = loc $startpos $endpos } }

(* ---- kernels ------------------------------------------------------------ *)

kernel_def:
  | KERNEL IDENT LPAREN param_list RPAREN effects_opt ARROW ret_ty where_opt
    perf_opt LBRACE stmts RBRACE
      { { kname = $2; kparams = $4; kwhere = $9; kret = $8;
          keffects = $6; kbody = $12; kperf = $10;
          kloc = loc $startpos $endpos } }

perf_opt:
  | /* vide */     { [] }
  | perf_clauses   { $1 }

perf_clauses:
  | perf_clause                 { [ $1 ] }
  | perf_clauses perf_clause    { $1 @ [ $2 ] }

perf_clause:
  | PERF COLON GE perf_num perf_unit LPAREN perf_targets RPAREN
      { { pv = $4; punit = $5; ptarget = $7; pcond = None } }
  | PERF COLON GE perf_num perf_unit LPAREN perf_targets RPAREN WHERE IDENT
      { { pv = $4; punit = $5; ptarget = $7; pcond = Some $10 } }
  | PERF COLON GE perf_num perf_unit LPAREN perf_targets RPAREN
    WHERE IDENT DOT IDENT
      (* 5.2.5 : conditional promise `where cpu.has_avx2` *)
      { { pv = $4; punit = $5; ptarget = $7;
          pcond = Some ($10 ^ "." ^ $12) } }

perf_targets:
  | separated_nonempty_list(COMMA, perf_tid) { $1 }

perf_tid:
  | IDENT { $1 }
  | CPU   { "CPU" }
  | GPU   { "GPU" }

perf_unit:
  | IDENT     { $1 }
  | GFLOPS_T  { "GFLOPS" }
  | GBPS      { "GB/s" }
  | MS_T      { "ms" }

perf_num:
  | INT   { float_of_int $1 }
  | FLOAT { $1 }

param_list:
  | /* vide */          { [] }
  | param_list_nc       { $1 }
  | param_list_nc COMMA { $1 }

param_list_nc:
  | param                  { [ $1 ] }
  | param_list_nc COMMA param { $1 @ [ $3 ] }

ret_ty:
  | BORROW ty  { TBorrow $2 }
  | OWNED ty   { TOwned $2 }
  | ty         { TOwned $1 }
  | ARROW ty   { TOwned $2 }   (* -> T (trait/effect) *)

param:
  | IDENT COLON owner ty
      { ($1, (match $3 with Some f -> f $4 | None -> TOwned $4),
         loc $startpos $endpos) }
  | AMP SELF
      { ("self", TBorrow (TNamed "Self"), loc $startpos $endpos) }
  | SELF
      { ("self", TNamed "Self", loc $startpos $endpos) }

owner:
  | /* vide */ { None }
  | BORROW     { Some (fun t -> TBorrow t) }
  | OWNED      { Some (fun t -> TOwned t) }
  | AMP ty     { Some (fun _ -> TBorrow $2) }
  | AMP MUT ty { Some (fun _ -> TMut $3) }

ty:
  | STAR CONST_ ty { TScalar Ptr }
  | scalar_ty { TScalar $1 }
  | LPAREN RPAREN { TUnit }
  | STRING_T  { TString }
  | CHAR_T    { TChar }
  | TENSOR LT scalar_ty COMMA LBRACKET separated_list(COMMA, dim) RBRACKET GT
      { TTensor { elem = $3; dims = $6 } }
  | VEC LT ty GT        { TVec $3 }
  | OPTION LT ty GT     { TOption $3 }
  | RESULT LT ty COMMA ty GT { TResult ($3, $5) }
  | MUT ty              { TMut $2 }
  | IDENT               { TNamed $1 }
  | IDENT LT ty_list GT { named_generic $1 $3 }
  | LPAREN ty COMMA ty RPAREN  { TTuple [$2; $4] }
  | LBRACKET ty SEMI INT RBRACKET { TArray ($2, $4) }

ty_list:
  | ty               { [ $1 ] }
  | ty_list COMMA ty { $1 @ [ $3 ] }

scalar_ty:
  | F32    { F32 }
  | F64    { F64 }
  | I32    { I32 }
  | U32    { U32 }
  | U8     { U8 }
  | BOOL   { Bool }
  | NAT    { Nat }
  | USIZE  { Usize }

dim:
  | INT   { DLit $1 }
  | IDENT { DVar $1 }

where_opt:
  | /* vide */      { [] }
  | WHERE where_groups { $2 }

where_groups:
  | ident_list COLON NAT                        { $1 }
  | where_groups COMMA ident_list COLON NAT     { $1 @ $3 }

ident_list:
  | separated_nonempty_list(COMMA, IDENT) { $1 }

effects_opt:
  | /* vide */                    { [ Pure ] }
  | BANG LBRACE effect_names RBRACE { $3 }

effect_names:
  | /* vide */                  { [ Pure ] }
  | eff_name                    { [ $1 ] }
  | effect_names COMMA eff_name { $1 @ [ $3 ] }

eff_name:
  | EFF_PURE     { Pure }
  | EFF_PANIC    { Panic }
  | EFF_IO       { IO }
  | EFF_ALLOC    { Alloc }
  | EFF_FS       { FS }
  | EFF_RANDOM   { Random }
  | EFF_TIMEOUT  { Timeout }
  | IDENT        { Custom $1 }

(* ---- corps : instructions ----------------------------------------------- *)

stmts:
  | /* vide */        { [] }
  | stmts stmt        { $1 @ [ $2 ] }
  | stmts SEMI        { $1 }

stmt:
  | UNSAFE block  { SUnsafe ($2, loc $startpos $endpos) }
  | OUT LBRACKET idx_list RBRACKET ASSIGN expr
      { SOut ($3, $6, loc $startpos $endpos) }
  | LET IDENT ASSIGN expr
      { SLet ($2, false, $4, loc $startpos $endpos) }
  | LET IDENT ASSIGN sched_pipe
      { SLet ($2, false, $4, loc $startpos $endpos) }
  | LET IDENT ASSIGN cpu_gpu_sched
      { SLet ($2, false, $4, loc $startpos $endpos) }
  | LET IDENT ASSIGN IDENT LBRACE struct_inits RBRACE
      { SLet ($2, false, EStructLit ($4, $6, loc $startpos $endpos),
              loc $startpos $endpos) }
  | LET MUT IDENT ASSIGN expr
      { SLet ($3, true, $5, loc $startpos $endpos) }
  | IDENT ASSIGN expr
      { SAssign ($1, $3, loc $startpos $endpos) }
  | IF expr block ELSE block
      { SIf ($2, $3, $5, loc $startpos $endpos) }
  | IF expr block
      { SIf ($2, $3, [], loc $startpos $endpos) }
  | WHILE expr block
      { SWhile ($2, $3, loc $startpos $endpos) }
  | LOOP block
      { SLoop ($2, loc $startpos $endpos) }
  | BREAK SEMI?
      { SBreak (loc $startpos $endpos) }
  | CONTINUE SEMI?
      { SContinue (loc $startpos $endpos) }
  | FOR IDENT IN expr block
      { SForIn ($2, $4, $5, loc $startpos $endpos) }
  | RETURN SEMI?
      { SReturn (None, loc $startpos $endpos) }
  | RETURN expr
      { SReturn (Some $2, loc $startpos $endpos) }
  | CONST_ IDENT COLON ty ASSIGN expr
      { SConst ($2, $6, loc $startpos $endpos) }
  | CONST_ IDENT ASSIGN expr
      { SConst ($2, $4, loc $startpos $endpos) }
  | HANDLE expr WITH LBRACE handle_arms RBRACE IN block
      { SHandle { harms = $5; hin = $8; hloc = loc $startpos $endpos } }
  | HANDLE expr WITH IDENT IN block
      { SSchedHandle { hscrut = $2; hsched = EVar ($4, loc $startpos $endpos);
                       hin = $6; hloc = loc $startpos $endpos } }
  | HANDLE expr WITH sched_lit IN block
      { SSchedHandle { hscrut = $2; hsched = $4; hin = $6;
                       hloc = loc $startpos $endpos } }
  | IDENT LPAREN arg_list RPAREN WITH IDENT SEMI?
      (* R3 : direct call of the kernel with a schedule as argument :
         matmul(A, B) with sched — desugared into handle ... with <schedule> *)
      { SSchedHandle { hscrut = ECall ($1, $3, loc $startpos $endpos);
                       hsched = EVar ($6, loc $startpos $endpos); hin = [];
                       hloc = loc $startpos $endpos } }
  | LET IDENT ASSIGN CPU DOT IDENT LPAREN RPAREN
      { SLet ($2, false, ESchedDefault ("CPU", loc $startpos $endpos),
              loc $startpos $endpos) }
  | LET IDENT ASSIGN GPU DOT IDENT LPAREN RPAREN
      { SLet ($2, false, ESchedDefault ("GPU", loc $startpos $endpos),
              loc $startpos $endpos) }
  | expr SEMI? %prec SEMI
      { SExpr ($1, loc $startpos $endpos) }

handle_arms:
  | handle_arm                   { [ $1 ] }
  | handle_arms handle_arm       { $1 @ [ $2 ] }

handle_arm:
  | IDENT FATARROW FN LPAREN ident_list RPAREN block
      { ($1, $5, $7) }

sched_lit:
  | IDENT LBRACE sched_lit_fields RBRACE
      { ESched ($1, $3, loc $startpos $endpos) }
  | CPU LBRACE sched_lit_fields RBRACE
      { ESched ("CPU", $3, loc $startpos $endpos) }
  | GPU LBRACE sched_lit_fields RBRACE
      { ESched ("GPU", $3, loc $startpos $endpos) }
  | CPU DOT IDENT LPAREN RPAREN
      { ESchedDefault ("CPU", loc $startpos $endpos) }
  | GPU DOT IDENT LPAREN RPAREN
      { ESchedDefault ("GPU", loc $startpos $endpos) }
  | sched_lit PIPE_GT IDENT LPAREN arg_list RPAREN
      { ESchedPipe ($1, $3, $5, loc $startpos $endpos) }
  | COMPOSE LPAREN sched_lit COMMA sched_lit RPAREN
      { ESchedComb ("compose", $3, $5, loc $startpos $endpos) }
  | FALLBACK_ LPAREN sched_lit COMMA sched_lit RPAREN
      { ESchedComb ("fallback", $3, $5, loc $startpos $endpos) }

(* schedule literal in a `let x = ...` : only CPU/GPU, the
   `IDENT { ... }` shape is reserved for struct literals (the conflict
   menhir reduce/reduce faisait parser `let c = Circle { ... }` comme une
   schedule value, eliminated afterwards by the strip of schedvals) *)
cpu_gpu_sched:
  | CPU LBRACE sched_lit_fields RBRACE
      { ESched ("CPU", $3, loc $startpos $endpos) }
  | GPU LBRACE sched_lit_fields RBRACE
      { ESched ("GPU", $3, loc $startpos $endpos) }

sched_lit_fields:
  | sched_lit_field                        { [ $1 ] }
  | sched_lit_fields COMMA sched_lit_field { $1 @ [ $3 ] }

sched_lit_field:
  | IDENT COLON expr             { ($1, $3) }
  | TILE COLON expr              { ("tile", $3) }
  | VECTORIZE COLON expr         { ("vectorize", $3) }
  | PARALLELIZE COLON expr       { ("parallelize", $3) }
  | ORDER COLON expr             { ("order", $3) }
  | BOUNDARY COLON expr          { ("boundary", $3) }
  | TARGET COLON expr            { ("target", $3) }
  | SHARED COLON expr            { ("shared", $3) }
  | IDENT COLON LPAREN RPAREN    { ($1, ETuple ([], loc $startpos $endpos)) }
  | IDENT COLON LPAREN expr RPAREN { ($1, $4) }
  | IDENT COLON LPAREN expr COMMA expr RPAREN { ($1, ETuple ([$4; $6], loc $startpos $endpos)) }
  | IDENT COLON TRUE   { ($1, ELit (LBool true, loc $startpos $endpos)) }
  | IDENT COLON FALSE  { ($1, ELit (LBool false, loc $startpos $endpos)) }
  | PARALLELIZE COLON THREADS  { ("parallelize", EVar ("threads", loc $startpos $endpos)) }
  | PARALLELIZE COLON NONE_    { ("parallelize", EVar ("none", loc $startpos $endpos)) }
  | ORDER COLON ROW_MAJOR      { ("order", EVar ("row_major", loc $startpos $endpos)) }
  | ORDER COLON COLUMN_MAJOR   { ("order", EVar ("column_major", loc $startpos $endpos)) }
  | BOUNDARY COLON CLAMP       { ("boundary", EVar ("clamp", loc $startpos $endpos)) }
  | BOUNDARY COLON ZERO_PAD    { ("boundary", EVar ("zero_pad", loc $startpos $endpos)) }

block:
  | LBRACE stmts RBRACE { $2 }

idx:
  | INT          { ILit $1 }
  | MINUS INT    { ILit (- $2) }
  | IDENT        { IVar $1 }
  | idx PLUS idx { IBin (Add, $1, $3) }
  | idx MINUS idx { IBin (Sub, $1, $3) }

idx_list:
  | separated_nonempty_list(COMMA, idx) { $1 }

(* ---- fns Phase 2 ---------------------------------------------------------- *)

fn_def:
  | FN MAIN LPAREN RPAREN LBRACE stmts RBRACE
      { { fname = "main"; fparams = []; fret = None; feffects = [ Pure ];
          fcomptime = false; fbody = $6; fpub = false; fgenerics = []; floc = loc $startpos $endpos } }
  | FN MAIN LPAREN RPAREN fn_suffix block
      { (match $5 with
         | (effs, ret) ->
           { fname = "main"; fparams = []; fret = ret; fcomptime = false; feffects = effs;
             fbody = $6; fpub = false; fgenerics = []; floc = loc $startpos $endpos }) }
  | FN IDENT LPAREN param_list RPAREN fn_suffix block
      { let ps = List.map (fun (n, t, l) ->
            let mut = match t with TMut _ -> true | _ -> false in
            let t = match t with
              | TMut u -> u | TBorrow u -> u | TOwned u -> u | _ -> t in
            (n, t, mut, l)) $4 in
        (match $6 with
         | (effs, ret) ->
           { fname = $2; fparams = ps; fret = ret; fcomptime = false; feffects = effs;
             fbody = $7; fpub = false; fgenerics = []; floc = loc $startpos $endpos }) }
  | FN IDENT LT generic_params GT LPAREN param_list RPAREN fn_suffix block
      { let ps = List.map (fun (n, t, l) ->
            let mut = match t with TMut _ -> true | _ -> false in
            let t = match t with
              | TMut u -> u | TBorrow u -> u | TOwned u -> u | _ -> t in
            (n, t, mut, l)) $7 in
        (match $9 with
         | (effs, ret) ->
           { fname = $2; fparams = ps; fret = ret; fcomptime = false; feffects = effs;
             fbody = $10; fpub = false; fgenerics = $4; floc = loc $startpos $endpos }) }

generic_params:
  | generic_param                      { [ $1 ] }
  | generic_params COMMA generic_param { $1 @ [ $3 ] }

generic_param:
  | IDENT                { ($1, []) }
  | IDENT COLON bounds   { ($1, $3) }

bounds:
  | IDENT             { [ $1 ] }
  | bounds PLUS IDENT { $1 @ [ $3 ] }

fn_suffix:
  | effects_opt ret_opt { ($1, $2) }
  | ret_opt effects_opt { ($2, $1) }

ret_opt:
  | /* vide */  { None }
  | ARROW ty    { Some $2 }

(* ---- tile declarations ---------------------------------------------------- *)

tile_decl:
  | TILE IDENT ASSIGN LPAREN INT COMMA INT RPAREN
      { { tname = $2; tdims = [ $5; $7 ]; tloc = loc $startpos $endpos } }
  | TILE IDENT ASSIGN LPAREN INT RPAREN
      { { tname = $2; tdims = [ $5 ]; tloc = loc $startpos $endpos } }

(* ---- schedules ------------------------------------------------------------- *)

schedule_def:
  | SCHEDULE IDENT ASSIGN sched_target LBRACE sched_fields RBRACE
      { { sname = $2; sfields = $6; sloc = loc $startpos $endpos } }

sched_target:
  | CPU   { "CPU" }
  | GPU   { "GPU" }
  | SPIRV { "SPIRV" }
  | METAL { "METAL" }

sched_fields:
  | /* vide */             { [] }
  | sched_fields sched_field { $1 @ [ $2 ] }
  | sched_fields SEMI      { $1 }
  | sched_fields COMMA     { $1 }

sched_field:
  | TILE COLON tile_val            { FTile ($3, loc $startpos $endpos) }
  | ORDER COLON order_val          { FOrder ($3, loc $startpos $endpos) }
  | VECTORIZE COLON INT            { FVectorize ($3, loc $startpos $endpos) }
  | PARALLELIZE COLON parallel_val { FParallelize ($3, loc $startpos $endpos) }
  | TARGET COLON CPU               { FTarget ("CPU", loc $startpos $endpos) }
  | TARGET COLON IDENT             { FTarget ($3, loc $startpos $endpos) }
  | BOUNDARY COLON boundary_val    { FBoundary ($3, loc $startpos $endpos) }
  | SHARED COLON TRUE              { FShared (true, loc $startpos $endpos) }
  | SHARED COLON FALSE             { FShared (false, loc $startpos $endpos) }

tile_val:
  | LPAREN INT COMMA INT RPAREN { TLit [ $2; $4 ] }
  | LPAREN INT COMMA RPAREN     { TLit [ $2 ] }
  | LPAREN INT RPAREN           { TLit [ $2 ] }
  | IDENT                       { TRef $1 }

order_val:
  | ROW_MAJOR    { RowMajor }
  | COLUMN_MAJOR { ColumnMajor }

parallel_val:
  | THREADS { true }
  | NONE_   { false }

boundary_val:
  | CLAMP    { Clamp }
  | ZERO_PAD { ZeroPad }

(* ---- expressions ----------------------------------------------------------- *)

expr:
  | expr BAR expr     { EBin (BitOr, $1, $3, loc $startpos $endpos) }
  | expr CARET expr   { EBin (BitXor, $1, $3, loc $startpos $endpos) }
  | expr AMP expr     { EBin (BitAnd, $1, $3, loc $startpos $endpos) }
  | expr SHL expr     { EBin (Shl, $1, $3, loc $startpos $endpos) }
  | expr SHR expr     { EBin (Shr, $1, $3, loc $startpos $endpos) }
  | expr STARSTAR expr { EPow ($1, $3, loc $startpos $endpos) }
  | expr OROR expr    { EBin (Or, $1, $3, loc $startpos $endpos) }
  | expr ANDAND expr  { EBin (And, $1, $3, loc $startpos $endpos) }
  | expr EQ expr      { EBin (Eq, $1, $3, loc $startpos $endpos) }
  | expr NEQ expr     { EBin (Ne, $1, $3, loc $startpos $endpos) }
  | expr LT expr      { EBin (Lt, $1, $3, loc $startpos $endpos) }
  | expr LE expr      { EBin (Le, $1, $3, loc $startpos $endpos) }
  | expr GT expr      { EBin (Gt, $1, $3, loc $startpos $endpos) }
  | expr GE expr      { EBin (Ge, $1, $3, loc $startpos $endpos) }
  | expr PLUS expr    { EBin (Add, $1, $3, loc $startpos $endpos) }
  | expr MINUS expr   { EBin (Sub, $1, $3, loc $startpos $endpos) }
  | expr STAR expr    { EBin (Mul, $1, $3, loc $startpos $endpos) }
  | expr SLASH expr   { EBin (Div, $1, $3, loc $startpos $endpos) }
  | expr PERCENT expr { EBin (Mod, $1, $3, loc $startpos $endpos) }
  | BANG expr         { EUn (Not, $2, loc $startpos $endpos) }
  | MINUS expr        %prec UMINUS { EUn (Neg, $2, loc $startpos $endpos) }
  | cast              { $1 }

cast:
  | postfix            { $1 }
  | cast AS ty         { ECast ($3, $1, loc $startpos $endpos) }

sched_pipe:
  | IDENT PIPE_GT IDENT LPAREN arg_list RPAREN
      { ESchedPipe (EVar ($1, loc $startpos $endpos), $3, $5, loc $startpos $endpos) }
  | CPU DOT IDENT LPAREN RPAREN PIPE_GT IDENT LPAREN arg_list RPAREN
      (* CPU.default() |> with_vectorize(16) *)
      { ESchedPipe (ESchedDefault ("CPU", loc $startpos $endpos), $7, $9,
                    loc $startpos $endpos) }
  | GPU DOT IDENT LPAREN RPAREN PIPE_GT IDENT LPAREN arg_list RPAREN
      { ESchedPipe (ESchedDefault ("GPU", loc $startpos $endpos), $7, $9,
                    loc $startpos $endpos) }

postfix:
  | primary { $1 }
  | IDENT LBRACKET idx_list RBRACKET
      { EIndex ($1, $3, loc $startpos $endpos) }
  | postfix DOT IDENT
      { EField ($1, $3, loc $startpos $endpos) }
  | postfix DOT IDENT LPAREN arg_list RPAREN
      { EMethod ($1, $3, $5, loc $startpos $endpos) }
  | postfix DOT IDENT LPAREN RPAREN
      { EMethod ($1, $3, [], loc $startpos $endpos) }
  | postfix QUESTION
      { EQuestion ($1, loc $startpos $endpos) }

call_name:
  | IDENT                     { $1 }
  | STRING_T                  { "String" }
  | call_name COLONCOLON IDENT { $1 ^ "::" ^ $3 }

%public primary:
  | AWAIT LPAREN RPAREN
      (* await() without an expression : keeps the Phase 4 E-ASYNC-001 path *)
      { ECall ("await", [], loc $startpos $endpos) }
  | AWAIT expr
      (* async/await Phase 5 : desugared into __tessel_await(e), rewritten into
         appel direct par phase3_lower ; E-ASYNC-003 si hors async fn *)
      { ECall ("__tessel_await", [ $2 ], loc $startpos $endpos) }
  | LPAREN RPAREN { EUnit (loc $startpos $endpos) }
  | SELF          { EVar ("self", loc $startpos $endpos) }
  | OROR expr     { EClosure ($2, loc $startpos $endpos) }
  | STRINGIFY_PAREN expr RPAREN { EStringify ($2, loc $startpos $endpos) }

  | AMP expr      { ERef ($2, false, loc $startpos $endpos) }
  | AMP MUT expr  { ERef ($3, true, loc $startpos $endpos) }
  | TILDE expr    { EUn (BitNot, $2, loc $startpos $endpos) }
  | STAR expr     { EDeref ($2, loc $startpos $endpos) }
  | LBRACKET separated_list(COMMA, expr) RBRACKET
      { EVed ($2, loc $startpos $endpos) }
  | INT    { ELit (LInt $1, loc $startpos $endpos) }
  | CHAR   { ELit (LChar $1, loc $startpos $endpos) }
  | STRING { EString ($1, loc $startpos $endpos) }
  | OK LPAREN expr RPAREN   { EOk ($3, loc $startpos $endpos) }
  | ERR LPAREN expr RPAREN  { EErr ($3, loc $startpos $endpos) }
  | SOME LPAREN expr RPAREN { ESome ($3, loc $startpos $endpos) }
  | NONE_KW { ENone (loc $startpos $endpos) }
  | FAIL_ LPAREN expr RPAREN { EFail ($3, loc $startpos $endpos) }
  | UNREACHABLE LPAREN RPAREN { EUnreachable (loc $startpos $endpos) }
  | TODO LPAREN RPAREN { ETodo (loc $startpos $endpos) }
  | MATCH expr LBRACE match_arms RBRACE
      { EMatch ($2, $4, loc $startpos $endpos) }
  | IDENT COLONCOLON IDENT LPAREN arg_list RPAREN
      { if $1 = "String" || $1 = "io" || $1 = "fs" || $1 = "math"
            || $1 = "time" || $1 = "std" then
          ECall ($1 ^ "::" ^ $3, $5, loc $startpos $endpos)
        else
          EOpCall ($1, $3, $5, loc $startpos $endpos) }
  | IDENT COLONCOLON IDENT LPAREN RPAREN
      { if $1 = "String" || $1 = "io" || $1 = "fs" || $1 = "math"
            || $1 = "time" || $1 = "std" then
          ECall ($1 ^ "::" ^ $3, [], loc $startpos $endpos)
        else
          EOpCall ($1, $3, [], loc $startpos $endpos) }

struct_inits:
  | struct_init                        { [ $1 ] }
  | struct_inits COMMA struct_init     { $1 @ [ $3 ] }
  | struct_inits COMMA                 { $1 }

struct_init:
  | IDENT COLON expr { ($1, $3) }

%public primary:
  | LPAREN expr COMMA expr RPAREN
      { ETuple ([$2; $4], loc $startpos $endpos) }
  | FLOAT  { ELit (LFloat $1, loc $startpos $endpos) }
  | TRUE   { ELit (LBool true, loc $startpos $endpos) }
  | FALSE  { ELit (LBool false, loc $startpos $endpos) }
  | IDENT ident_suffix
      { (match $2 with
         | None -> EVar ($1, loc $startpos $endpos)
         | Some args -> ECall ($1, args, loc $startpos $endpos)) }
  | SUM LPAREN expr FOR IDENT IN expr DOTDOT expr RPAREN
      { ESum { body = $3; var = $5; lo = $7; hi = $9; eloc = loc $startpos $endpos } }
  | TILES LPAREN expr COMMA expr RPAREN
      { ETiles ($3, $5, loc $startpos $endpos) }
    | PANIC LPAREN expr RPAREN
      { EPanic ($3, loc $startpos $endpos) }
  | PANIC LPAREN STRING RPAREN
      { EPanic (EString ($3, loc $startpos $endpos), loc $startpos $endpos) }
  | LPAREN expr RPAREN { $2 }

match_arms:
  | match_arm                      { [ $1 ] }
  | match_arms COMMA match_arm     { $1 @ [ $3 ] }
  | match_arms COMMA               { $1 }

match_arm:
  | pattern FATARROW expr { ($1, $3, loc $startpos $endpos) }

pattern:
  | IDENT        { if $1 = "_" then PWild (loc $startpos $endpos)
                   else PBind ($1, loc $startpos $endpos) }
  | INT          { PLit (LInt $1, loc $startpos $endpos) }
  | MINUS INT    { PLit (LInt (- $2), loc $startpos $endpos) }
  | TRUE         { PLit (LBool true, loc $startpos $endpos) }
  | FALSE        { PLit (LBool false, loc $startpos $endpos) }
  | CHAR         { PLit (LChar $1, loc $startpos $endpos) }
  | NONE_KW      { PNone (loc $startpos $endpos) }
  | OK LPAREN pattern RPAREN   { POk ($3, loc $startpos $endpos) }
  | ERR LPAREN pattern RPAREN  { PErr ($3, loc $startpos $endpos) }
  | SOME LPAREN pattern RPAREN { PSome ($3, loc $startpos $endpos) }
  | LPAREN pattern COMMA pattern RPAREN { PTuple ([$2; $4], loc $startpos $endpos) }

ident_suffix:
  | /* vide */               { None }
  | LPAREN arg_list RPAREN   { Some $2 }
  | LPAREN RPAREN            { Some [] }

arg_list:
  | separated_nonempty_list(COMMA, expr) { $1 }
