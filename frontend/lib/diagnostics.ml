(* Colored and contextual rendering of errors, in a pedagogical format :
     error[E-SHAPE-001]: incompatible tensor shapes in `matmul`
       --> bad_shape.tes:3:11
        |
      3 | let c = matmul(a, b)
        |         ^^^^^^^^^^^^
        = expected  K = 4  (from `a` : Tensor<f32, [3, 4]>)
        = found    K = 7  (from `b` : Tensor<f32, [7, 5]>)
        = hint: `a` and `b` must share dimension K
   No automatic fix : we show, explain, and suggest. *)

let read_source_line file line =
  if file = "" then None
  else
    try
      let ic = open_in file in
      let rec go n =
        try
          let l = input_line ic in
          if n = line then (close_in ic; Some l) else go (n + 1)
        with End_of_file -> close_in ic; None
      in
      go 1
    with Sys_error _ -> None

(* ANSI *)
let c_red s = "\027[1;31m" ^ s ^ "\027[0m"
let c_bold s = "\027[1m" ^ s ^ "\027[0m"
let c_cyan s = "\027[1;36m" ^ s ^ "\027[0m"
let c_green s = "\027[32m" ^ s ^ "\027[0m"
let c_dim s = "\027[2m" ^ s ^ "\027[0m"

let render ?(color = true) (e : Error.t) : string =
  let b = Buffer.create 512 in
  let add fmt = Printf.ksprintf (Buffer.add_string b) fmt in
  let styled f s = if color then f s else s in
  (* header : cause *)
  add "%s: %s\n"
    (styled c_red (Printf.sprintf "error[%s]" e.code))
    (styled c_bold e.msg);
  (* location + source excerpt *)
  if e.file <> "" then begin
    add "  %s %s:%d:%d\n"
      (styled c_cyan "-->")
      e.file e.line e.col;
    match read_source_line e.file e.line with
    | Some src when e.end_line = e.line ->
      let num = string_of_int e.line in
      let pad = String.make (String.length num) ' ' in
      add "%s |\n" pad;
      add "%s | %s\n" num src;
      let col0 = max 1 e.col - 1 in
      let span = max 1 (e.end_col - e.col + 1) in
      let span = min span (max 1 (String.length src - col0)) in
      add "%s | %s%s\n"
        pad
        (String.make col0 ' ')
        (styled c_green (String.make span '^'))
    | Some _ ->
      let num = string_of_int e.line in
      add "%s | %s\n" num "...";
      let col0 = max 1 e.col - 1 in
      add "%s | %s%s\n" num (String.make col0 ' ') (String.make 4 '^')
    | None -> ()
  end;
  (* expected / found conflict, aligned *)
  let label_w =
    let w = 0 in
    let w = match e.expected with Some _ -> max w 8 | None -> w in
    match e.found with Some _ -> max w 5 | None -> w
  in
  let fmt_conflict (v, src) = Printf.sprintf "%-*s  %s  (%s)" label_w v "" src in
  (match e.expected with
   | Some c -> add "  %s\n" (styled c_dim ("= " ^ fmt_conflict c))
   | None -> ());
  (match e.found with
   | Some c -> add "  %s\n" (styled c_dim ("= " ^ fmt_conflict c))
   | None -> ());
  List.iter
    (fun h -> add "  %s %s\n" (styled c_dim "=") (styled c_bold ("hint: " ^ h)))
    e.hints;
  Buffer.contents b
