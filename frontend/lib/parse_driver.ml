(* Parsing driver : tokenisation + Menhir invocation. This module is
   separate from Resolve : Resolve's import-loader calls it (merging of
   imports), and the parser would otherwise create a cycle Parse_driver ->
   Parser -> Phase3_lower -> Resolve -> Parse_driver (the async registry is
   in Ast since this fix). Nothing depends on Parse_driver -> no more cycle. *)
open Ast

(* unicode normalization : >= → >= (the sedlex ppx does not accept the
   multibyte literal in patterns) *)
let normalize_utf8 (src : string) : string =
  let ge = "\xe2\x89\xa5" in
  let b = Buffer.create (String.length src) in
  let n = String.length src in
  let i = ref 0 in
  while !i < n do
    if !i + 2 < n && String.sub src !i 3 = ge then begin
      Buffer.add_string b ">=";
      i := !i + 3
    end else begin
      Buffer.add_char b src.[!i];
      incr i
    end
  done;
  Buffer.contents b

let parse_src ?(file = "input.tes") (src : string) : program =
  let src = normalize_utf8 src in
  Lexer.current_file := file;
  Lexer.precheck src;
  let lb = Sedlexing.Utf8.from_string src in
  Sedlexing.set_filename lb file;
  let std = Lexing.from_string src in
  let next_token (_ : Lexing.lexbuf) : Parser.token =
    let tok = Lexer.next lb in
    if Sys.getenv_opt "TESSEL_TOKENS" <> None then
      Printf.eprintf "[tok] %s\n"
        (match tok with
         | Parser.IDENT s -> "IDENT " ^ s
         | Parser.STRING s -> "STR " ^ s
         | Parser.LT -> "LT" | Parser.GT -> "GT" | Parser.FN -> "FN"
         | Parser.INT n -> Printf.sprintf "INT %d" n
         | Parser.EOF -> "EOF"
         | _ -> "other");
    let (p1, p2) = Sedlexing.lexing_positions lb in
    std.Lexing.lex_start_p <- p1;
    std.Lexing.lex_curr_p <- p2;
    tok
  in
  try Parser.program next_token std
  with Parser.Error ->
    let p1, p2 = Sedlexing.lexing_positions lb in
    Error.raise_
      (Error.mk_at ~code:Error.e_parse
         ~msg:"syntax error"
         ~file
         ~line:p1.Lexing.pos_lnum
         ~col:(p1.Lexing.pos_cnum - p1.Lexing.pos_bol + 1)
         ~end_line:p2.Lexing.pos_lnum
         ~end_col:(p2.Lexing.pos_cnum - p2.Lexing.pos_bol + 1)
         ~hints:["the full grammar is described in spec/grammar.md"] ())

let parse_file path =
  let ic =
    try open_in path
    with Sys_error _ ->
      Error.raise_
        (Error.mk_file ~code:Error.e_parse
           ~msg:(Printf.sprintf "cannot read `%s`" path)
           ~hints:["check that the file exists"] ())
  in
  let n = in_channel_length ic in
  let src = really_input_string ic n in
  close_in ic;
  parse_src ~file:path src
