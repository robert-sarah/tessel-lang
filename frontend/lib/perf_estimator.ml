(* Phase 5 R2/R4 : analytical performance estimation.
   Model : est_gflops = 8 × (1 + vectorize/2) × threads × cache_factor(tile)
   - 8 GFLOPS : reference AVX2 f32 scalar throughput (1 stream);
   - vectorize : SIMD throughput (8 f32/vec AVX-256 → ×5, 16 → ×9);
   - threads : ×2 (2 cores of the measurement machine);
   - cache_factor : 16 → 1.0, 32 → 1.1, 64 → 1.2 (L2), 128 → 1.1 (L3).
   Symbolic dimensions are resolved to the bench size 1024
   (last test size of the backend harness). *)

open Ast

let default_dim = 1024

type est = {
  gflops : float;            (* estimated throughput (calibrated if the calib exists) *)
  gflops_backend : float;    (* estimate × backend calibration ratio *)
  gflops_theoretical : float;(* raw theoretical estimate (without calibration) *)
  gflop_total : float;  (* arithmetic volume *)
  time_ms : float;      (* estimated time *)
  mem_mib : float;      (* buffer memory *)
  bw_gos : float;       (* achieved bandwidth *)
  iters : int;          (* output elements *)
  depth : int;          (* reduction depth *)
}

(* calibration : measured/theoretical ratio written by tesselc --perf-check
   (build/.perf-calib.json). The compiler "learns" the real speed of
   its backend as measurements accumulate (spirit of 4.6). *)
let calib_file = "build/.perf-calib.json"

(* extraction of "ratio": X from the JSON without a Str dependency *)
let calib_ratio () : float =
  (try
     let ic = open_in calib_file in
     let n = in_channel_length ic in
     let s = really_input_string ic n in
     close_in ic;
     (match String.index_opt s 'r' with
      | None -> 1.0
      | Some _ ->
        let rec find p =
          if p + 5 <= String.length s - 1 && String.sub s p 5 = "ratio" then Some p
          else if p >= String.length s - 1 then None
          else find (p + 1)
        in
        (match find 0 with
         | None -> 1.0
         | Some p ->
           let rest = String.sub s (p + 5) (String.length s - p - 5) in
           (match String.index_opt rest ':' with
            | None -> 1.0
            | Some i ->
              let rest = String.sub rest (i + 1) (String.length rest - i - 1) in
              let rest =
                String.trim
                  (match String.index_opt rest ',' with
                   | Some j -> String.sub rest 0 j
                   | None -> rest)
              in
              (try
                 float_of_string
                   (String.trim
                      (match String.index_opt rest '}' with
                       | Some j -> String.sub rest 0 j
                       | None -> rest))
               with _ -> 1.0))))
   with _ -> 1.0)

let rec has_sum (sts : stmt list) : bool =
  List.exists
    (fun s ->
      match s with
      | SOut (_, e, _) -> has_sum_expr e
      | SIf (_, a, b, _) -> has_sum a || has_sum b
      | SWhile (_, bl, _) -> has_sum bl
      | SLoop (bl, _) -> has_sum bl
      | SHandle { hin; _ } | SSchedHandle { hin; _ } -> has_sum hin
      | SUnsafe (bl, _) -> has_sum bl
      | _ -> false)
    sts

and has_sum_expr (e : expr) : bool =
  match e with
  | ESum _ -> true
  | EBin (_, a, b, _) -> has_sum_expr a || has_sum_expr b
  | EUn (_, a, _) -> has_sum_expr a
  | ECall (_, args, _) | EOpCall (_, _, args, _) ->
    List.exists has_sum_expr args
  | EMethod (r, _, args, _) -> has_sum_expr r || List.exists has_sum_expr args
  | _ -> false

(* reduction depth : bound of the sum (literal or 1024) *)
let rec sum_depth (e : expr) : int option =
  match e with
  | ESum { hi; _ } ->
    (match hi with
     | ELit (LInt n, _) -> Some n
     | _ -> Some default_dim)
  | EBin (_, a, b, _) -> (match sum_depth a with Some x -> Some x | None -> sum_depth b)
  | ECall (_, args, _) | EOpCall (_, _, args, _) ->
    let rec go = function
      | [] -> None
      | a :: r -> (match sum_depth a with Some x -> Some x | None -> go r)
    in
    go args
  | _ -> None

let rec count_ops (e : expr) : int =
  match e with
  | EBin ((Mul | Div | Add | Sub), a, b, _) ->
    1 + count_ops a + count_ops b
  | EBin (_, a, b, _) -> count_ops a + count_ops b
  | EUn (_, a, _) -> count_ops a
  | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.fold_left (fun acc a -> acc + count_ops a) 0 args
  | EMethod (r, _, args, _) -> count_ops r + List.fold_left (fun acc a -> acc + count_ops a) 0 args
  | ESum { body; _ } -> count_ops body
  | _ -> 0

let dummy_ep : loc = { file = ""; line = 0; col = 0; end_line = 0; end_col = 0 }

let dim_of (t : t) : int list =
  match t with
  | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) | TMut (TTensor x) ->
    List.map (function DLit n -> n | _ -> default_dim) x.dims
  | _ -> []

let prod l = List.fold_left ( * ) 1 l

let tile_of (s : schedule option) : int =
  match s with
  | Some s ->
    (match List.find_opt
             (function FTile _ -> true | _ -> false)
             s.sfields
     with
     | Some (FTile (TLit d, _)) -> List.fold_left max 1 d
     | _ -> 32)
  | None -> 32

let vec_of (s : schedule option) : int =
  match s with
  | Some s ->
    (match List.find_opt (function FVectorize _ -> true | _ -> false) s.sfields with
     | Some (FVectorize (v, _)) -> v
     | _ -> 1)
  | None -> 1

let threads_of (s : schedule option) : bool =
  match s with
  | Some s ->
    List.exists (function FParallelize (true, _) -> true | _ -> false) s.sfields
  | None -> false

let cache_factor (tile : int) : float =
  if tile <= 16 then 1.0
  else if tile <= 32 then 1.1
  else if tile <= 64 then 1.2
  else 1.1

let est_gflops ~(vec : int) ~(threads : bool) ~(tile : int) : float =
  8.0 *. (1.0 +. float_of_int vec /. 2.0)
  *. (if threads then 2.0 else 1.0)
  *. cache_factor tile

(* full estimate for a kernel with (or without) a schedule *)
let estimate (_env : Resolve.env) (k : kernel) (s : schedule option) : est =
  let ret_dims = dim_of k.kret in
  let iters = prod (if ret_dims = [] then [ default_dim ] else ret_dims) in
  let depth =
    if has_sum k.kbody then
      let rec find (sts : stmt list) : int =
        match sts with
        | [] -> default_dim
        | (SOut (_, e, _) | SExpr (e, _)) :: r ->
          (match sum_depth e with Some x -> x | None -> find r)
        | _ :: r -> find r
      in
      find k.kbody
    else 1
  in
  let ops = List.fold_left (fun acc s -> acc + count_ops (match s with SOut (_, e, _) -> e | SExpr (e, _) -> e | _ -> EUnit dummy_ep)) 0 k.kbody in
  let flops_per = max 2 ops in
  let gflop_total = float_of_int (flops_per * iters * depth) /. 1e9 in
  let vec = vec_of s in
  let threads = threads_of s in
  let tile = tile_of s in
  let theoretical = est_gflops ~vec ~threads ~tile in
  let ratio = calib_ratio () in
  let gflops = theoretical *. ratio in
  let time_ms = gflop_total /. gflops *. 1000.0 in
  (* memory : inputs + output *)
  let elems =
    List.fold_left (fun acc (_, pt, _) -> acc + prod (dim_of pt)) 0 k.kparams
    + iters
  in
  let mem_mib = float_of_int (elems * 4) /. (1024.0 *. 1024.0) in
  let bw_gos = if time_ms > 0.0 then (float_of_int (elems * 4) /. 1e9) /. (time_ms /. 1000.0) else 0.0 in
  { gflops; gflops_backend = gflops; gflops_theoretical = theoretical;
    gflop_total; time_ms; mem_mib; bw_gos; iters; depth }
