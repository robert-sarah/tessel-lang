(* Tests shape inference : matmul [3,4]x[4,5] -> [3,5], mismatch -> E-SHAPE-001 *)

let failures = ref 0
let check name cond =
  if cond then Printf.printf "ok  %s\n" name
  else begin incr failures; Printf.printf "FAIL %s\n" name end

let expect_code name code src =
  try
    let prog = Tesselc.Parse_driver.parse_src ~file:"test.tes" src in
    let env = Tesselc.Resolve.run ~file:"test.tes" prog in
    Tesselc.Shape.run env;
    Tesselc.Types.run env;
    check name false
  with Tesselc.Error.TesselError e ->
    check name (e.Tesselc.Error.code = code)

let expect_ok name src =
  try
    let prog = Tesselc.Parse_driver.parse_src ~file:"test.tes" src in
    let env = Tesselc.Resolve.run ~file:"test.tes" prog in
    Tesselc.Shape.run env;
    Tesselc.Types.run env;
    check name true
  with Tesselc.Error.TesselError e ->
    Printf.printf "  (unexpected error: %s)\n" e.Tesselc.Error.msg;
    check name false

let matmul_src a_dims b_dims ret_dims = Printf.sprintf {|
kernel matmul(A: borrow Tensor<f32, %s>, B: borrow Tensor<f32, %s>) -> owned Tensor<f32, %s>
where M, K, N : Nat
{
    out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)
}
|} a_dims b_dims ret_dims

let () =
  (* inference : consistent concrete dims *)
  expect_ok "matmul([3,4],[4,5]) -> [3,5]" (matmul_src "[3, 4]" "[4, 5]" "[3, 5]");
  (* same symbolic shapes *)
  expect_ok "matmul([M,K],[K,N]) -> [M,N]" (matmul_src "[M, K]" "[K, N]" "[M, N]");
  (* wrong ret -> conflict via out[i, j] *)
  expect_code "matmul([3,4],[4,5]) -> [3,4] : E-SHAPE-001" Tesselc.Error.e_shape
    (matmul_src "[3, 4]" "[4, 5]" "[3, 4]");
  (* inconsistent K between A and B *)
  expect_code "matmul([3,4],[7,5]) : E-SHAPE-001" Tesselc.Error.e_shape
    (matmul_src "[3, 4]" "[7, 5]" "[3, 5]");
  (* blur : symbolic identity *)
  expect_ok "blur([H,W,3]) -> [H,W,3]" {|
kernel blur(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1, j, c] + img[i+1, j, c]
                  + img[i, j-1, c] + img[i, j+1, c]) / 4
}
|};
  (* add : same shapes required *)
  expect_ok "add([N],[N]) ok" {|
kernel add(x: borrow Tensor<f32, [N]>, y: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] + y[i]
}
|};
  (* dimension not declared in where *)
  expect_code "dim missing from where : E-SHAPE-001" Tesselc.Error.e_shape {|
kernel m(x: borrow Tensor<f32, [Q]>) -> owned Tensor<f32, [Q]>
where N : Nat
{
    out[i] = x[i]
}
|};
  (* too many indices *)
  expect_code "too many indices : E-SHAPE-001" Tesselc.Error.e_shape {|
kernel m(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i, j] = x[i, j]
}
|};
  if !failures = 0 then print_endline "shape_test: ALL OK" else begin
    Printf.printf "shape_test: %d failures\n" !failures; exit 1
  end
