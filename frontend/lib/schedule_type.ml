(* Phase 5 R3 : validation of schedule fields (known values). *)

open Ast

let valid_vec (v : int) : bool = List.mem v [ 4; 8; 16 ]
let valid_target (t : string) : bool =
  List.mem t
    [ "cpu"; "aarch64"; "wasm"; "vulkan"; "cuda"; "metal"; "apple"; "spirv" ]
let valid_order (o : order) : bool =
  match o with RowMajor | ColumnMajor -> true
let valid_boundary (b : boundary) : bool =
  match b with Clamp | ZeroPad -> true

(* retourne les avertissements (non bloquants) *)
let check_fields (name : string) (fields : sched_field list) : string list =
  let warns = ref [] in
  List.iter
    (function
      | FVectorize (v, _) when not (valid_vec v) ->
        warns := Printf.sprintf "%s : vectorize %d hors {4, 8, 16}" name v :: !warns
      | FTarget (t, _) when not (valid_target (String.lowercase_ascii t)) ->
        warns := Printf.sprintf "%s : unknown target `%s`" name t :: !warns
      | _ -> ())
    fields;
  List.rev !warns
