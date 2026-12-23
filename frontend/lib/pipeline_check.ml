(* Pipeline checking Phase 2 :
   - each stage must be a known kernel ;
   - the output of stage k must compose with the input of stage k+1
     (E-PIPE-001) : element, rank, dimension literals ;
   - synthesized effects : union of the effects of the stages + Alloc if > 1 stage.
     The table is consulted by Effects for fns that call a
     pipeline (E-PIPE-002). *)

open Ast

(* effects synthesized per pipeline : name -> eff list *)
let synth_effects : (string, eff list) Hashtbl.t = Hashtbl.create 8

let eff_union a b = List.sort_uniq compare (a @ b)

let rank_of (t : t) : int =
  match t with
  | TTensor { dims; _ } | TBorrow (TTensor { dims; _ }) | TOwned (TTensor { dims; _ }) ->
    List.length dims
  | _ -> 0

let tensor_of (t : t) : tensor option =
  match t with
  | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) -> Some x
  | _ -> None

let dims_compatible (a : dim) (b : dim) : bool =
  match a, b with
  | DLit x, DLit y -> x = y
  | _ -> true   (* variables : coherent renaming accepted *)

let check_pipeline (env : Resolve.env) (p : pipeline) : unit =
  let stages =
    List.map
      (fun name ->
        match Hashtbl.find_opt env.kernels name with
        | Some k -> (name, k)
        | None ->
          Error.raise_
            (Error.mk ~code:Error.e_pipe1
               ~msg:(Printf.sprintf "stage `%s` : unknown kernel" name)
               ~loc:p.ploc
               ~hints:[Printf.sprintf "define the kernel `%s` in the unit" name] ()))
      p.pstages
  in
  if stages = [] then
    Error.raise_
      (Error.mk ~code:Error.e_pipe1
         ~msg:(Printf.sprintf "pipeline `%s` without a stage" p.pname)
         ~loc:p.ploc ~hints:["chain at least one kernel : a |> b"] ());
  (* successive compositions *)
  let check_pair (ka_name, ka) (kb_name, kb) : unit =
    let ra = tensor_of ka.kret in
    let rb =
      match kb.kparams with
      | (_, pt, _) :: _ -> tensor_of pt
      | [] -> None
    in
    match ra, rb with
    | Some ta, Some tb ->
      if ta.elem <> tb.elem then
        Error.raise_
          (Error.mk ~code:Error.e_pipe1
             ~msg:(Printf.sprintf "pipeline `%s` : `%s` produces %s but `%s` expects %s"
                     p.pname ka_name (Ast.ty_to_string ka.kret) kb_name
                     (Ast.ty_to_string
                        (match List.hd kb.kparams with (_, pt, _) -> pt)))
             ~loc:p.ploc
             ~expected:(Some (Printf.sprintf "Tensor<%s, ...>" (scalar_to_string tb.elem),
                              Printf.sprintf "input of `%s`" kb_name))
             ~found:(Some (Printf.sprintf "Tensor<%s, ...>" (scalar_to_string ta.elem),
                           Printf.sprintf "output of `%s`" ka_name))
             ~hints:["insert a conversion or reorder the stages"] ())
      else if List.length ta.dims <> List.length tb.dims then
        Error.raise_
          (Error.mk ~code:Error.e_pipe1
             ~msg:(Printf.sprintf "pipeline `%s` : incompatible rank between `%s` and `%s`"
                     p.pname ka_name kb_name)
             ~loc:p.ploc
             ~hints:["the ranks (number of dimensions) must coincide"] ())
      else
        List.iter2
          (fun a b ->
            if not (dims_compatible a b) then
              Error.raise_
                (Error.mk ~code:Error.e_pipe1
                   ~msg:(Printf.sprintf "pipeline `%s` : incompatible dimension (%s vs %s)"
                           p.pname (dim_to_string a) (dim_to_string b))
                   ~loc:p.ploc
                   ~hints:["literal dimensions must coincide"] ()))
          ta.dims tb.dims
    | _ ->
      Error.raise_
        (Error.mk ~code:Error.e_pipe1
           ~msg:(Printf.sprintf "pipeline `%s` : `%s` and `%s` do not compose (tensors expected)"
                   p.pname ka_name kb_name)
           ~loc:p.ploc ~hints:[] ())
  in
  let rec pair prev = function
    | [] -> ()
    | cur :: rest ->
      (match prev with
       | Some pk -> check_pair pk cur
       | None -> ());
      pair (Some cur) rest
  in
  ignore (pair None stages);
  (* synthesized effects *)
  let stage_effs =
    List.fold_left (fun acc (_, k) -> eff_union acc k.keffects) [ Pure ] stages
  in
  (* intermediate buffers always require Alloc *)
  let effs = eff_union stage_effs [ Alloc ] in
  Hashtbl.replace synth_effects p.pname effs

let run (env : Resolve.env) : unit =
  Hashtbl.iter (fun _ p -> check_pipeline env p) env.pipelines
