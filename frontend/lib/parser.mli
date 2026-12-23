
(* The type of tokens. *)

type token = 
  | ZERO_PAD
  | WITH
  | WHILE
  | WHERE
  | VECTORIZE
  | VEC
  | USIZE
  | USE
  | UNSAFE
  | UNREACHABLE
  | U8
  | U32
  | TYPE_
  | TRUE
  | TRAIT
  | TODO
  | TILES
  | TILE
  | TILDE
  | THREADS
  | TENSOR
  | TARGET
  | SUM
  | STRUCT
  | STRING_T
  | STRINGIFY_PAREN
  | STRING of (string)
  | STARSTAR
  | STAR
  | SPIRV
  | SOME
  | SLASH
  | SHR
  | SHL
  | SHARED
  | SEMI
  | SELF
  | SCHEDULE
  | RPAREN
  | ROW_MAJOR
  | RETURN
  | RESUME
  | RESULT
  | RBRACKET
  | RBRACE
  | QUESTION
  | PUB
  | PLUS
  | PIPE_GT
  | PIPELINE
  | PERF
  | PERCENT
  | PARALLELIZE
  | PANIC
  | OWNED
  | OUT
  | OROR
  | ORDER
  | OPTION
  | OK
  | NONE_KW
  | NONE_
  | NEQ
  | NAT
  | MUT
  | MS_T
  | MOD_
  | MINUS
  | METAL
  | MATCH
  | MAIN
  | MACRO
  | LT
  | LPAREN
  | LOOP
  | LET
  | LE
  | LBRACKET
  | LBRACE
  | KERNEL
  | INT of (int)
  | IN
  | IMPORT
  | IMPL
  | IF
  | IDENT of (string)
  | I32
  | HASH
  | HANDLE
  | GT
  | GPU
  | GFLOPS_T
  | GE
  | GBPS
  | FOR
  | FN
  | FLOAT of (float)
  | FATARROW
  | FALSE
  | FALLBACK_
  | FAIL_
  | F64
  | F32
  | ERR
  | EQ
  | EOF
  | ENUM
  | ELSE
  | EFF_TIMEOUT
  | EFF_RANDOM
  | EFF_PURE
  | EFF_PANIC
  | EFF_IO
  | EFF_FS
  | EFF_ALLOC
  | EFFECT
  | DOTDOT
  | DOT
  | CPU
  | CONTINUE
  | CONST_
  | COMPTIME
  | COMPOSE
  | COMMA
  | COLUMN_MAJOR
  | COLONCOLON
  | COLON
  | CLAMP
  | CHAR_T
  | CHAR of (char)
  | CARET
  | BREAK
  | BOUNDARY
  | BORROW
  | BOOL
  | BAR
  | BANG
  | AWAIT
  | ATTR of (string)
  | AS_
  | ASYNC
  | ASSIGN
  | AS
  | ARROW
  | ANDAND
  | AMP
  | ABORT_

(* This exception is raised by the monolithic API functions. *)

exception Error

(* The monolithic API. *)

val program: (Lexing.lexbuf -> token) -> Lexing.lexbuf -> (Ast.program)
