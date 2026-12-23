(* Typechecker, effects, ownership, schedule tests: all 10 codes *)

let failures = ref 0
let check name cond =
  if cond then Printf.printf "ok  %s\n" name
  else begin incr failures; Printf.printf "FAIL %s\n" name end

let full_check src =
  let prog = Tesselc.Parse_driver.parse_src ~file:"test.tes" src in
  let env = Tesselc.Resolve.run ~file:"test.tes" prog in
  Tesselc.Shape.run env;
  Tesselc.Types.run env;
  Tesselc.Effects.run env;
  Tesselc.Ownership.run env;
  Tesselc.Schedule_check.run env

let expect_code name code src =
  try
    full_check src;
    check name false
  with Tesselc.Error.TesselError e ->
    check name (e.Tesselc.Error.code = code)

let expect_ok name src =
  try full_check src; check name true
  with Tesselc.Error.TesselError e ->
    Printf.printf "  (unexpected error: %s)\n" e.Tesselc.Error.msg;
    check name false

let () =
  (* typechecker *)
  expect_ok "f32 + f32 -> f32" {|
kernel a(x: borrow Tensor<f32, [N]>, y: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] + y[i]
}
|};
  expect_ok "u8 + i32 -> i32 promotion -> u8 (blur)" {|
kernel b(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1, j, c] + img[i+1, j, c]) / 4
}
|};
  expect_ok "f32 * 2.0 (adaptive literal)" {|
kernel s(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] * 2.0
}
|};
  expect_code "f32 + bool -> E-TYPE-001" Tesselc.Error.e_type {|
kernel t(x: borrow Tensor<f32, [N]>, flag: bool) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] + flag
}
|};
  (* effets *)
  expect_code "panic in pure kernel -> E-EFFECT-001" Tesselc.Error.e_effect {|
kernel f(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = panic("boom")
}
|};
  expect_ok "panic declared ! { Panic }" {|
kernel f(x: borrow Tensor<f32, [N]>) ! { Panic } -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = panic("boom")
}
|};
  (* ownership *)
  expect_code "use after move -> E-OWN-001" Tesselc.Error.e_own_1 {|
kernel take(x: owned Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i]
}

kernel scale(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] * 2.0
}

kernel bad(x: owned Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    let y = take(x)
    out[i] = scale(x)
}
|};
  expect_code "double borrow -> E-OWN-002" Tesselc.Error.e_own_2 {|
kernel add(x: borrow Tensor<f32, [N]>, y: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] + y[i]
}

kernel bad2(a: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = add(a, a)
}
|};
  (* schedules *)
  expect_code "target GPU -> E-SCHED-001" Tesselc.Error.e_sched {|
kernel b(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = img[i-1, j, c]
}

schedule b = CPU {
    tile: (32, 32)
    target: quantum
    boundary: clamp
}
|};
  expect_code "stencil without boundary -> E-SCHED-001" Tesselc.Error.e_sched {|
kernel b(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = img[i-1, j, c]
}

schedule b = CPU {
    tile: (32, 32)
}
|};
  expect_code "vectorize 7 -> E-SCHED-001" Tesselc.Error.e_sched {|
kernel s(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i]
}

schedule s = CPU {
    tile: (32,)
    vectorize: 7
}
|};
  expect_ok "schedule blur complet" {|
kernel b(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1, j, c] + img[i+1, j, c]
                  + img[i, j-1, c] + img[i, j+1, c]) / 4
}

schedule b = CPU {
    tile: (32, 32)
    order: row_major
    vectorize: 8
    parallelize: threads
    boundary: clamp
}
|};
  if !failures = 0 then print_endline "types_test: ALL OK" else begin
    Printf.printf "types_test: %d failures\n" !failures; exit 1
  end
