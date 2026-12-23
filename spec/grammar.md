# Tessel grammar — EBNF v1.0 (frozen)

EBNF of the forms actually parsed by `frontend/lib/parser.mly` (menhir)
+ `lexer.ml` (sedlex). This grammar is frozen for 1.0.x: any
extension goes through a major version. The emulated/out-of-scope forms
are marked (*not implemented*).

```
program     = item* ;
item        = kernel | schedule | fn_def | pipeline | struct_def | enum_def
            | trait_def | impl_def | effect_def | mod_def | use_decl
            | import | tile_decl | const_def | type_alias | macro_def ;
fn_def      = ["pub"] "fn" IDENT [generics] "(" [param {"," param}] ")"
              ["->" ty] [effs] block ;
kernel      = "kernel" IDENT "(" [param {"," param} [","]] ")"
              [effs] "->" ret_ty [where] [perf_promise] "{" stmt* "}" ;
param       = ["mut"] IDENT ":" ["borrow"|"owned"] ty ;
ret_ty      = ["borrow"|"owned"] ty ;
ty          = scalar | "Tensor" "<" scalar "," "[" [dims] "]" ">"
            | "borrow" ty | "owned" ty | "mut" ty | "(" ty ")" | "unit"
            | "String" | "Vec" "<" ty ">" | "Option" "<" ty ">"
            | "Result" "<" ty "," ty ">" | "char"
            | "HashMap" "<" ty "," ty ">" | "BTreeMap" "<" ty "," ty ">"
            | "HashSet" "<" ty ">" | "BTreeSet" "<" ty ">"
            | "VecDeque" "<" ty ">" | "Path" | "Duration" | "Instant"
            | "Channel" "<" ty ">" | IDENT (* named struct *)
            | "[" ty ";" INT "]" | "(" ty "," ty ")" (* tuple *)
            | "*" ("const"|"mut") ty ;               (*not implemented*)
scalar      = "f32"|"f64"|"i32"|"u32"|"u8"|"bool"|"Nat"|"usize"
            | "i8"|"i16"|"i64"|"u16"|"u64" (*parsed*) ;
effs        = "!" "{" [eff {"," eff} "}" ; eff = IDENT | "Pure"|"Panic"
            |"IO"|"Alloc"|"FS"|"Random"|"Timeout"|"GPU"|"Threads"|"Net"
            |"Async"|"Wasm"|"Fail" "<" ty ">" ;
where       = "where" ident_list ":" "Nat" {"," ident_list ":" "Nat"}
            ["Perf" ":" perf_expr (*R2*)] ;
perf_promise= "Perf" ":" (">="|"≥") NUMBER ("GFLOPS"|"GB/s"|"ms")
              "(" target_list ")" ;
generics    = "<" IDENT [":" trait_bound {"," trait_bound}]
              {"," IDENT [":" trait_bound]} ">" ;
trait_bound = IDENT ["+" IDENT] ;

schedule    = "schedule" IDENT "=" ("CPU"|"GPU"|"WASM"|"SPIRV"|"Metal")
              "{" field* "}" ;
field       = "tile" ":" tile_val | "order" ":" order_val
            | "vectorize" ":" INT | "parallelize" ":" ("threads"|"none")
            | "target" ":" ("CPU"|"vulkan"|"cuda"|"metal"|IDENT)
            | "boundary" ":" ("clamp"|"zero_pad"|"wrap"|"reflect")
            | "shared" ":" ("true"|"false")
            | "memory" ":" ("global"|"shared"|"constant"|"local") ;
tile_val    = "(" INT ["," INT] [","] ")" | IDENT ;
order_val   = "row_major"|"column_major"|"hilbert"|"morton"
            | "(" "block" "," "thread" ")" ;
(* hilbert/morton/block-thread: parsed, CPU codegen rejects them in 1.0 *)

pipeline    = ["pub"] "pipeline" IDENT ":" ty "->" ty [where]
              "{" stage {"|>" stage} "}" ;
stage       = IDENT ;
struct_def  = ["pub"] "struct" IDENT "{" [IDENT ":" ty {"," IDENT ":" ty}] "}" ;
enum_def    = ["pub"] "enum" IDENT "{" variant {"," variant} "}" ;
trait_def   = ["pub"] "trait" IDENT "{" (fn_sig | assoc_type)* "}" ;
impl_def    = "impl" [generics] IDENT "for" ty "{" fn_def* "}" ;
effect_def  = "effect" IDENT "{" fn_sig+ "}" ;
mod_def     = ["pub"] "mod" IDENT "{" item* "}" ;
use_decl    = "use" path ["::" IDENT] ;
import      = "import" STRING ["as" IDENT] ;
tile_decl   = "tile" IDENT "=" "(" INT ["," INT] ")" ;
const_def   = "const" IDENT ":" ty "=" ("comptime" call | expr) ;
type_alias  = "type" IDENT "=" ty ;
macro_def   = "macro" IDENT "(" idents ")" block ;

async_fn    = "async" "fn" IDENT ... ;     (* parsed as fn + Async *)
unsafe_fn   = "unsafe" "fn" IDENT ... ;
comptime_fn = "comptime" "fn" IDENT ... ;
attribute   = "#" "[" IDENT ["(" args ")"] "]" ;   (*tokenized, not consumed*)

stmt        = out_write | let_stmt | assign | while_stmt | for_in | loop_stmt
            | if_stmt | match_stmt | expr_stmt | return_stmt | break
            | continue | handle_expr | unsafe_block | panic_stmt ;
out_write   = "out" "[" idx_list "]" "=" expr ;
let_stmt    = "let" ["mut"] IDENT ["=" expr] ;
assign      = IDENT "=" expr ;
while_stmt  = "while" expr block ;
for_in      = "for" IDENT "in" expr block ;
match_stmt  = "match" expr "{" (pattern "=>" expr "," )* "}" ;
pattern     = literal | IDENT | "(" ")" | "Ok" "(" pattern ")"
            | "Err" "(" pattern ")" | "Some" "(" pattern ")"
            | "None" | "_" | IDENT "{" ... "}" ;

expr        = pipeline_expr | logic_or ;
pipeline_expr = expr "|>" expr ;               (* pipelines + schedules *)
logic_or    = logic_and { "||" logic_and } ;
logic_and   = bitor { "&&" bitor } ;
bitor       = bitxor { "|" bitxor } ;
bitxor      = bitand { "^" bitand } ;
bitand      = equality { "&" equality } ;
equality    = compare { ("=="|"!=") compare } ;
compare     = shift { ("<"|"<="|">"|">=") shift } ;
shift       = power { ("<<"|">>") power } ;
power       = additive { "**" additive } ;
additive    = multiplicative { ("+"|"-") multiplicative } ;
multiplicative = unary { ("*"|"/"|"%") unary } ;
unary       = ("!"|"-"|"&"|"&mut"|"*") unary | postfix ;
postfix     = primary { "[" idx_list "]" | "(" [args] ")"
            | "." IDENT [ "(" [args] ")" ] | "?" | "as" scalar
            | ".await" } ;
primary     = INT | FLOAT | CHAR | STRING (interpolation "{v}")
            | "true" | "false" | IDENT | "(" expr ")" | "(" expr "," expr ")"
            | "[" exprs "]" | struct_lit | closure | sum | tiles | panic
            | handle_expr | comptime_call | sched_expr | "fail" "(" expr ")"
            | "unreachable" "(" ")" | "todo" "(" ")" | spawn_expr ;
closure     = "||" [idents] expr ;
struct_lit  = IDENT "{" [IDENT ":" expr {"," ...}] "}" ;
sum         = "sum" "(" expr "for" IDENT "in" expr ".." expr ")" ;
tiles       = "tiles" "(" expr "," expr ")" ;
panic_stmt  = "panic" "(" STRING ")" ;
handle_expr = "handle" expr "with" "{" handle_arm+ "}" "in" block
            | "handle" expr "with" sched_lit "in" block ;
handle_arm  = IDENT "=>" "fn" "(" idents ")" block ;
sched_expr  = ("CPU"|"GPU") "{" sched_lit_fields "}"
            | ("CPU"|"GPU") "." "default" "(" ")"
            | sched_expr "|>" ("with_tile"|"with_vectorize"|"with_parallelize"
               |"with_order"|"with_boundary"|"with_shared"|"with_target")
               "(" args ")"
            | "compose" "(" sched_expr "," sched_expr ")"
            | "fallback" "(" sched_expr "," sched_expr ")" ;
spawn_expr  = "thread" "::" "spawn" "(" "||" call ")" ;
comptime_call = "comptime" call ;
idx         = INT | IDENT | idx ("+"|"-") INT_or_IDENT ;
```

Implemented keywords (lexer.ml / parser.mly): kernel, schedule, fn, let,
mut, import, use, tile, where, borrow, owned, out, sum, for, in, if, else,
while, loop, break, continue, return, match, struct, enum, trait, impl,
mod, pub, effect, handle, with, resume, abort, const, type, macro, comptime,
unsafe, spawn, await, stringify, compose, fallback, Perf, tensor/scalars,
CPU/GPU/SPIRV/Metal, row_major/column_major, clamp/zero_pad, shared,
boundary, target, vectorize, parallelize, order, threads, none, Pure, IO,
Alloc, FS, Random, Timeout, Net, Async, Wasm, Panic, Pure.

`#[...]` attributes: tokenized (ATTR) but no production consumes
them in 1.0 — reserved.

Forbidden/out of 1.0: typed multi-argument closures, explicit lifetimes,
Rc/Arc, RefCell, f16, trait objects (dyn), try/catch (no exceptions).
