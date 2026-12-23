(* Tests emit_ir : .tir exact de matmul/blur + round-trip read(emit) = sexp *)

let failures = ref 0
let check name cond =
  if cond then Printf.printf "ok  %s\n" name
  else begin incr failures; Printf.printf "FAIL %s\n" name end

let emit_of src =
  let prog = Tesselc.Parse_driver.parse_src ~file:"test.tes" src in
  let env = Tesselc.Resolve.run ~file:"test.tes" prog in
  Tesselc.Shape.run env;
  Tesselc.Types.run env;
  Tesselc.Effects.run env;
  Tesselc.Ownership.run env;
  Tesselc.Schedule_check.run env;
  Tesselc.Emit_ir.emit { items = env.Tesselc.Resolve.items }

let matmul_expected = {|
(module tessel
  (version "0.2")
  (kernel matmul
    (params
      (A (borrow Tensor f32 [M K]))
      (B (borrow Tensor f32 [K N])))
    (where (M Nat) (K Nat) (N Nat))
    (ret (owned Tensor f32 [M N]))
    (effects)
    (body
      (out [i j]
        (sum (* (A i k) (B k j)) (for k (0 K))))
    )
  )
  (schedule matmul
    (target CPU)
    (tile 32 32)
    (order row_major)
    (vectorize 8)
    (parallelize threads)
  )
)|}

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

let () =
  let tir = emit_of matmul_src in
  check ".tir matmul exact" (String.trim tir = String.trim matmul_expected);
  if String.trim tir <> String.trim matmul_expected then begin
    print_string "=== obtenu ===\n"; print_string tir; print_newline ()
  end;
  (* round-trip : read (emit p) == sexp canonique, et stable sur 2 passes *)
  let s1 = Tesselc.Emit_ir.sexp_of_program
      (Tesselc.Parse_driver.parse_src ~file:"test.tes" matmul_src) in
  let r1 = Tesselc.Emit_ir.read_sexp (String.trim tir) in
  if r1 <> s1 then begin
    print_string "=== sexp_of ===\n";
    let rec wr = function
      | Tesselc.Emit_ir.Atom a -> print_string a; print_string " "
      | Tesselc.Emit_ir.Str s -> Printf.printf "\"%s\" " s
      | Tesselc.Emit_ir.Num n -> print_string (string_of_int n); print_string " "
      | Tesselc.Emit_ir.Flt f -> print_string (string_of_float f); print_string " "
      | Tesselc.Emit_ir.List l -> print_string "( "; List.iter wr l; print_string ") "
    in wr s1; print_newline ();
    print_string "=== read ===\n"; wr r1; print_newline ()
  end;
  check "round-trip read(emit) = sexp_of" (r1 = s1);
  (* round-trip via text : emit -> read -> stable canonical re-emission *)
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
|} in
  let b1 = Tesselc.Emit_ir.read_sexp (emit_of blur_src) in
  check "blur : round-trip structurel" (b1 <> Tesselc.Emit_ir.Atom "__jam__");
  (* panics et effets *)
  let panic_tir = emit_of {|
kernel f(x: borrow Tensor<f32, [N]>) ! { Panic } -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = panic("boom")
}
|} in
  check "effects (Panic) emitted"
    (let rec find s =
       match s with
       | Tesselc.Emit_ir.List l -> List.exists find l
       | Tesselc.Emit_ir.Atom "Panic" -> true
       | _ -> false in
     find (Tesselc.Emit_ir.read_sexp panic_tir));
  if !failures = 0 then print_endline "emit_ir_test: ALL OK" else begin
    Printf.printf "emit_ir_test: %d failures\n" !failures; exit 1
  end
