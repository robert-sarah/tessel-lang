(* Parser tests : matmul/blur -> correct AST, invalid syntax -> E-PARSE *)

let failures = ref 0
let check name cond =
  if cond then Printf.printf "ok  %s\n" name
  else begin incr failures; Printf.printf "FAIL %s\n" name end

let parse src = Tesselc.Parse_driver.parse_src ~file:"test.tes" src

let expect_parse_err name src =
  try
    let _ = parse src in
    check name false
  with Tesselc.Error.TesselError e ->
    check name (e.Tesselc.Error.code = Tesselc.Error.e_parse)

let matmul_src = {|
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
|}

let blur_src = {|
kernel blur(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1, j, c] + img[i+1, j, c]
                  + img[i, j-1, c] + img[i, j+1, c]) / 4
}

schedule blur = CPU {
    tile: (32, 32)
    order: row_major
    vectorize: 8
    parallelize: threads
    boundary: clamp
}
|}

let () =
  (match parse matmul_src with
   | { items = [ Tesselc.Ast.KItem k; Tesselc.Ast.SItem s ] } ->
     check "matmul : 2 items" true;
     check "matmul : name" (k.Tesselc.Ast.kname = "matmul");
     check "matmul : 2 params borrow" (
       List.for_all
         (fun (_, t, _) ->
           match t with Tesselc.Ast.TBorrow _ -> true | _ -> false)
         k.Tesselc.Ast.kparams);
     check "matmul : where M,K,N" (k.Tesselc.Ast.kwhere = [ "M"; "K"; "N" ]);
     (match s.Tesselc.Ast.sfields with
      | [ Tesselc.Ast.FTile (Tesselc.Ast.TLit [ 32; 32 ], _);
          Tesselc.Ast.FOrder (Tesselc.Ast.RowMajor, _);
          Tesselc.Ast.FVectorize (8, _);
          Tesselc.Ast.FParallelize (true, _) ] ->
        check "matmul : schedule fields" true
      | _ -> check "matmul : schedule fields" false)
   | _ -> check "matmul : structure AST" false);
  (match parse blur_src with
   | { items = [ Tesselc.Ast.KItem k; _ ] } ->
     check "blur : kernel" (k.Tesselc.Ast.kname = "blur");
     (* offsets i-1 / i+1 in the body *)
     let has_offset =
       let idx = function
         | Tesselc.Ast.IBin _ -> true
         | _ -> false in
       let rec expr = function
         | Tesselc.Ast.EIndex (_, idxs, _) -> List.exists idx idxs
         | Tesselc.Ast.EBin (_, a, b, _) -> expr a || expr b
         | _ -> false in
       let stmt = function
         | Tesselc.Ast.SOut (_, e, _) -> expr e
         | _ -> false in
       List.exists stmt k.Tesselc.Ast.kbody in
     check "blur : stencil access with offsets" has_offset
   | _ -> check "blur : structure AST" false);
  (* trailing comma, 1D tile, if/else, let, tiles(), as, panic *)
  (match parse {|
kernel m(A: borrow Tensor<f32, [N]>,) -> owned Tensor<f32, [N]>
where N : Nat
{
    let s = tiles(N, 32)
    if s > 0 {
        out[i] = x as f32
    } else {
        out[i] = 0.0
    }
}
|} with
   | { items = [ Tesselc.Ast.KItem _ ] } -> check "extras : tiles/as/if/let" true
   | _ -> check "extras : tiles/as/if/let" false);
  expect_parse_err "invalid syntax" "kernel x(";
  expect_parse_err "match forbidden" "kernel m() -> f32 { out[i] = match x with _ -> 1 }";
  (* Phase 2 : non-main fns are allowed *) ignore "fn helper() { let a = 1 }";
  if !failures = 0 then print_endline "parser_test: ALL OK" else begin
    Printf.printf "parser_test: %d failures\n" !failures; exit 1
  end
