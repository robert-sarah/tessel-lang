(* Sedlex lexer — tokenises 100% of the Phase 1 grammar.
   Line // and block /* */ comments (non-nested), no String literals
   outside import/panic, no macros. Yields the Menhir tokens
   of the Parser module directly. *)

open Sedlexing

let current_file = ref ""   (* set by the driver before tokenisation *)

let bad_char c loc =
  ignore c; ignore loc;
  Error.raise_
    (Error.mk_at ~code:Error.e_parse
       ~msg:"unexpected character"
       ~file:!current_file ~line:1 ~col:1 ~end_line:1 ~end_col:2
       ~hints:["valid tokens are listed in spec/grammar.md"] ())

let err_at ~msg ~line ~col ~end_col ?(hints = []) () =
  Error.raise_
    (Error.mk_at ~code:Error.e_parse ~msg
       ~file:!current_file ~line ~col ~end_line:line ~end_col
       ~hints ())

(* Checks the balance of block comments and strings before
   tokenisation, for clean error messages. *)
let precheck src =
  let n = String.length src in
  let rec go i =
    if i >= n then ()
    else match src.[i] with
      | '/' when i + 1 < n && src.[i + 1] = '*' ->
        (try
           let close = String.index_from src (i + 2) '*' in
           if close + 1 < n && src.[close + 1] = '/' then go (close + 2)
           else go (i + 2)
         with Not_found ->
           err_at ~msg:"unterminated block comment"
             ~line:1 ~col:(i + 1) ~end_col:(i + 3)
             ~hints:["close the comment with `*/`"] ())
      | '"' ->
        (try
           let close = String.index_from src (i + 1) '"' in
           go (close + 1)
         with Not_found ->
           err_at ~msg:"unterminated string"
             ~line:1 ~col:(i + 1) ~end_col:(i + 2)
             ~hints:["close the string with a backtick quote"] ())
      | _ -> go (i + 1)
  in
  go 0

let keywords =
  [ "kernel", Parser.KERNEL;
    "schedule", Parser.SCHEDULE;
    "fn", Parser.FN;
    "main", Parser.MAIN;
    "let", Parser.LET;
    "import", Parser.IMPORT;
    "async", Parser.ASYNC;
    "await", Parser.AWAIT;
    "tile", Parser.TILE;
    "where", Parser.WHERE;
    "borrow", Parser.BORROW;
    "owned", Parser.OWNED;
    "out", Parser.OUT;
    "sum", Parser.SUM;
    "for", Parser.FOR;
    "in", Parser.IN;
    "if", Parser.IF;
    "else", Parser.ELSE;
    "true", Parser.TRUE;
    "false", Parser.FALSE;
    "panic", Parser.PANIC;
    "as", Parser.AS;
    "tiles", Parser.TILES;
    "Perf", Parser.PERF;
    "GFLOPS", Parser.GFLOPS_T;
    "GB/s", Parser.GBPS;
    "ms", Parser.MS_T;
    "compose", Parser.COMPOSE;
    "fallback", Parser.FALLBACK_;
    "CPU", Parser.CPU;
    "threads", Parser.THREADS;
    "none", Parser.NONE_;
    "row_major", Parser.ROW_MAJOR;
    "column_major", Parser.COLUMN_MAJOR;
    "clamp", Parser.CLAMP;
    "zero_pad", Parser.ZERO_PAD;
    "target", Parser.TARGET;
    "order", Parser.ORDER;
    "vectorize", Parser.VECTORIZE;
    "parallelize", Parser.PARALLELIZE;
    "boundary", Parser.BOUNDARY;
    "Nat", Parser.NAT;
    "f32", Parser.F32;
    "f64", Parser.F64;
    "i32", Parser.I32;
    "u32", Parser.U32;
    "u8", Parser.U8;
    "bool", Parser.BOOL;
    "usize", Parser.USIZE;
    "Tensor", Parser.TENSOR;
    (* Phase 2 *)
    "match", Parser.MATCH;
    "while", Parser.WHILE;
    "loop", Parser.LOOP;
    "break", Parser.BREAK;
    "continue", Parser.CONTINUE;
    "return", Parser.RETURN;
    "const", Parser.CONST_;
    "macro", Parser.MACRO;
    "comptime", Parser.COMPTIME;
    "unsafe", Parser.UNSAFE;
    "type", Parser.TYPE_;
    "struct", Parser.STRUCT;
    "enum", Parser.ENUM;
    "pipeline", Parser.PIPELINE;
    "mut", Parser.MUT;
    "Ok", Parser.OK;
    "Err", Parser.ERR;
    "Some", Parser.SOME;
    "None", Parser.NONE_KW;
    "fail", Parser.FAIL_;
    "unreachable", Parser.UNREACHABLE;
    "todo", Parser.TODO;
    "String", Parser.STRING_T;
    "Vec", Parser.VEC;
    "Option", Parser.OPTION;
    "Result", Parser.RESULT;
    "char", Parser.CHAR_T;
    "IO", Parser.EFF_IO;
    "Alloc", Parser.EFF_ALLOC;
    "FS", Parser.EFF_FS;
    "Random", Parser.EFF_RANDOM;
    "Timeout", Parser.EFF_TIMEOUT;
    "Panic", Parser.EFF_PANIC;
    "Pure", Parser.EFF_PURE;
    (* Phase 3 *)
    "trait", Parser.TRAIT;
    "impl", Parser.IMPL;
    "mod", Parser.MOD_;
    "pub", Parser.PUB;
    "effect", Parser.EFFECT;
    "handle", Parser.HANDLE;
    "use", Parser.USE;
    "self", Parser.SELF;
    "with", Parser.WITH;
    "GPU", Parser.GPU;
    "SPIRV", Parser.SPIRV;
    "shared", Parser.SHARED;
    "METAL", Parser.METAL;
    "Self", Parser.SELF ]

let rec next (lb : Sedlexing.lexbuf) : Parser.token =
  match%sedlex lb with
  | (' ' | '\t' | '\r' | '\n') -> next lb
  | "//", Star (Compl '\n') -> next lb
  | "/*", Star ((Compl '*') | ('*', Compl '/')), "*/" -> next lb
  | Plus ('0'..'9'), '.', Plus ('0'..'9') ->
    Parser.FLOAT (float_of_string (Utf8.lexeme lb))
  | Plus ('0'..'9') ->
    let s = Utf8.lexeme lb in
    (match int_of_string_opt s with
     | Some v -> Parser.INT v
     | None ->
       let _, pos = Sedlexing.lexing_positions lb in
       err_at ~msg:(Printf.sprintf "integer `%s` out of range (max i32)" s)
         ~line:pos.Lexing.pos_lnum ~col:(pos.Lexing.pos_cnum - pos.Lexing.pos_bol + 1)
         ~end_col:(pos.Lexing.pos_cnum - pos.Lexing.pos_bol + 1 + String.length s) ())
  | ('_' | 'a'..'z' | 'A'..'Z'), Star (('_' | 'a'..'z' | 'A'..'Z' | '0'..'9')) ->
    let s = Utf8.lexeme lb in
    (match List.assoc_opt s keywords with
     | Some tok -> tok
     | None -> Parser.IDENT s)
  | '"', Star (Compl '"'), '"' ->
    let s = Utf8.lexeme lb in
    Parser.STRING (String.sub s 1 (String.length s - 2))
  | "->" -> Parser.ARROW
  | "==" -> Parser.EQ
  | "!=" -> Parser.NEQ
  | "<=" -> Parser.LE
  | ">=" -> Parser.GE
  | "GB/s" -> Parser.GBPS
  | "stringify(" -> Parser.STRINGIFY_PAREN
| "&&" -> Parser.ANDAND
  | "||" -> Parser.OROR
  | ".." -> Parser.DOTDOT
  | "=" -> Parser.ASSIGN
  | ':' -> Parser.COLON
  | ',' -> Parser.COMMA
  | ';' -> Parser.SEMI
  | '(' -> Parser.LPAREN
  | ')' -> Parser.RPAREN
  | '[' -> Parser.LBRACKET
  | ']' -> Parser.RBRACKET
  | '{' -> Parser.LBRACE
  | '}' -> Parser.RBRACE
  | '<' -> Parser.LT
  | '>' -> Parser.GT
  | '+' -> Parser.PLUS
  | '-' -> Parser.MINUS
  | "'.'" -> Parser.CHAR (Uchar.to_char (Sedlexing.lexeme_char lb 1))
  | "|>" -> Parser.PIPE_GT
  | "::" -> Parser.COLONCOLON
  | '.' -> Parser.DOT
  | '#' -> Parser.HASH
  | '&' -> Parser.AMP
  | '|' -> Parser.BAR
  | '^' -> Parser.CARET
  | '~' -> Parser.TILDE
  | '?' -> Parser.QUESTION
  | "<<" -> Parser.SHL
  | ">>" -> Parser.SHR
  | "**" -> Parser.STARSTAR
  | "=>" -> Parser.FATARROW
  | '*' -> Parser.STAR
  | '/' -> Parser.SLASH
  | '%' -> Parser.PERCENT
  | '!' -> Parser.BANG
  | '"' ->
    let _, pos = Sedlexing.lexing_positions lb in
    err_at ~msg:"unterminated string"
      ~line:pos.Lexing.pos_lnum ~col:(pos.Lexing.pos_cnum - pos.Lexing.pos_bol + 1)
      ~end_col:(pos.Lexing.pos_cnum - pos.Lexing.pos_bol + 2)
      ~hints:["close the string with a backtick quote"] ()
  | eof -> Parser.EOF
  | _ ->
    let u = Sedlexing.lexeme_char lb 0 in
    let _, pos = Sedlexing.lexing_positions lb in
    let line = pos.Lexing.pos_lnum in
    let col = pos.Lexing.pos_cnum - pos.Lexing.pos_bol + 1 in
    let c = if Uchar.to_int u >= 32 && Uchar.to_int u < 127 then
        String.make 1 (Char.chr (Uchar.to_int u))
      else Printf.sprintf "U+%04X" (Uchar.to_int u) in
    Error.raise_
      (Error.mk_at ~code:Error.e_parse
         ~msg:(Printf.sprintf "unexpected character `%s`" c)
         ~file:!current_file ~line ~col ~end_line:line ~end_col:(col + 1)
         ~hints:["valid tokens are listed in spec/grammar.md"] ())

(* entry point : lexbuf + tokenizer, positions and filename set *)
let make_lexbuf ?(file = "input.tes") src =
  current_file := file;
  precheck src;
  let lb = Sedlexing.Utf8.from_string src in
  Sedlexing.set_filename lb file;
  lb
