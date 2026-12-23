(* Tests lexer : 50+ tokens reconnus, tokens invalides -> E-PARSE-001 *)

let failures = ref 0
let check name cond =
  if cond then Printf.printf "ok  %s\n" name
  else begin incr failures; Printf.printf "FAIL %s\n" name end

let tokens_of src =
  let lb = Tesselc.Lexer.make_lexbuf ~file:"test.tes" src in
  let rec go acc =
    match Tesselc.Lexer.next lb with
    | Tesselc.Parser.EOF -> List.rev acc
    | t -> go (t :: acc)
  in
  go []

let expect_parse_err name src =
  try
    let _ = tokens_of src in
    check name false
  with Tesselc.Error.TesselError e ->
    check name (e.Tesselc.Error.code = Tesselc.Error.e_parse)

let () =
  (* 1) all keywords *)
  let kw_src =
    String.concat " "
      [ "kernel"; "schedule"; "fn"; "main"; "let"; "import"; "tile"; "where";
        "borrow"; "owned"; "out"; "sum"; "for"; "in"; "if"; "else"; "true";
        "false"; "panic"; "as"; "tiles"; "CPU"; "threads"; "none";
        "row_major"; "column_major"; "clamp"; "zero_pad"; "target"; "order";
        "vectorize"; "parallelize"; "boundary"; "Nat"; "f32"; "f64"; "i32";
        "u32"; "u8"; "bool"; "usize"; "Tensor" ] in
  let toks = tokens_of kw_src in
  check "42 keywords tokenised" (List.length toks = 42);
  (* 2) operators and punctuation *)
  let ops = tokens_of "+ - * / % == != < <= > >= && || ! = -> : , ; ( ) [ ] { } .." in
  check "26 operators/punctuation" (List.length ops = 26);
  (* 3) literals *)
  (match tokens_of "42 3.14 true false" with
   | [ Tesselc.Parser.INT 42; Tesselc.Parser.FLOAT f; Tesselc.Parser.TRUE; Tesselc.Parser.FALSE ] ->
     check "int/float/bool literals" (f = 3.14)
   | _ -> check "int/float/bool literals" false);
  (* 4) identifiants *)
  (match tokens_of "matmul A_m1 x" with
   | [ Tesselc.Parser.IDENT "matmul"; Tesselc.Parser.IDENT "A_m1"; Tesselc.Parser.IDENT "x" ] ->
     check "identifiants" true
   | _ -> check "identifiants" false);
  (* 5) strings *)
  (match tokens_of "\"./matmul.tes\" \"msg\"" with
   | [ Tesselc.Parser.STRING "./matmul.tes"; Tesselc.Parser.STRING "msg" ] -> check "strings" true
   | _ -> check "strings" false);
  (* 6) line + block comments (non-nested) *)
  let toks = tokens_of "// ligne\n42 /* bloc\n multi */ 7" in
  (match toks with [ Tesselc.Parser.INT 42; Tesselc.Parser.INT 7 ] -> check "commentaires" true
   | _ -> check "commentaires" false);
  (* 7) real program : 50+ tokens *)
  let matmul = {|
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
{
    out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)
}

schedule matmul = CPU {
    tile: (32, 32)
    order: row_major
    vectorize: 8
    parallelize: threads
}
|} in
  let n = List.length (tokens_of matmul) in
  check (Printf.sprintf "matmul.tes : %d tokens" n) (n >= 50);
  (* 8) tokens invalides -> E-PARSE-001 *)
  expect_parse_err "invalid character (@)" "42 @ 7";
  expect_parse_err "unterminated string" "\"abc";
  expect_parse_err "unterminated block comment" "/* abc";
  expect_parse_err "integer out of range" "99999999999999999999";
  if !failures = 0 then print_endline "lexer_test: ALL OK" else begin
    Printf.printf "lexer_test: %d failures\n" !failures; exit 1
  end
