(* Shape inference : unification of dimensions (M, K, N, H, W ...)
   between tensor positions, index variables and sum bounds.
   Conflict -> E-SHAPE-001 with expected/found and provenances.
   Unbound variables stay symbolic (runtime dimensions). *)

open Ast

(* union-find sur les noms de dimensions / variables d'index *)
type binding = { value : int option; origin : string; bloc : loc }

type ctx = {
  parent : (string, string) Hashtbl.t;   (* child -> parent *)
  values : (string, binding) Hashtbl.t;  (* root -> value *)
  where_vars : string list;
}

let find c x =
  let rec go y =
    match Hashtbl.find_opt c.parent y with
    | Some p when p <> y -> go p
    | _ -> y
  in
  let r = go x in
  (match Hashtbl.find_opt c.parent x with Some _ -> Hashtbl.replace c.parent x r | None -> ());
  r

let link c a b =
  let ra = find c a and rb = find c b in
  if ra <> rb then begin
    let (child, root) =
      if Hashtbl.mem c.values ra then (rb, ra) else (ra, rb) in
    Hashtbl.replace c.parent child root;
    (match Hashtbl.find_opt c.values child with
     | Some v ->
       (match Hashtbl.find_opt c.values root with
        | None -> Hashtbl.replace c.values root v
        | Some _ -> ())
     | None -> ())
  end

let set_value c x n origin bloc =
  let r = find c x in
  match Hashtbl.find_opt c.values r with
  | Some { value = Some v; origin = o; bloc = _oloc } when v <> n ->
    let display =
      let where = List.filter (fun w -> find c w = r) c.where_vars in
      match where with w :: _ -> w | [] -> r
    in
    Error.raise_
      (Error.mk ~code:Error.e_shape
         ~msg:"incompatible tensor shapes"
         ~loc:bloc
         ~expected:(Some (Printf.sprintf "%s = %d" display v, o))
         ~found:(Some (Printf.sprintf "%s = %d" display n, origin))
         ~hints:[Printf.sprintf "tensors accessed through `%s` must share that dimension" display] ())
  | Some _ -> ()
  | None -> Hashtbl.replace c.values r { value = Some n; origin; bloc }

(* variable de base d'un index : (i-1)+0 -> i *)
let base_var idx =
  let rec go = function
    | IVar x -> Some x
    | IBin (_, a, _) -> go a
    | _ -> None
  in
  go idx

type tensors = (string, tensor) Hashtbl.t

let origin_of tname t =
  Printf.sprintf "from `%s` : Tensor<%s, %s>"
    tname (scalar_to_string t.elem) (dims_to_string t.dims)

let rec walk_expr c tensors e =
  match e with
  | EIndex (name, idxs, loc) ->
    (match Hashtbl.find_opt tensors name with
     | Some t ->
       List.iteri
         (fun i idx ->
           if i < List.length t.dims then begin
             match base_var idx with
             | Some x ->
               (match List.nth t.dims i with
                | DVar v -> link c x v
                | DLit n -> set_value c x n (origin_of name t) loc)
             | None -> ()
           end
           else
             Error.raise_
               (Error.mk ~code:Error.e_shape
                  ~msg:(Printf.sprintf "too many indices in `%s`" name)
                  ~loc
                  ~hints:[Printf.sprintf "`%s` has rank %d" name (List.length t.dims)] ()))
         idxs
     | None -> ())
  | ESum { body; var; hi; _ } ->
    (match hi with
     | EVar (v, _) when List.mem v c.where_vars -> link c var v
     | _ -> ());
    walk_expr c tensors body
  | EBin (_, a, b, _) -> walk_expr c tensors a; walk_expr c tensors b
  | EUn (_, a, _) -> walk_expr c tensors a
  | ECast (_, a, _) -> walk_expr c tensors a
  | ETiles (a, b, _) -> walk_expr c tensors a; walk_expr c tensors b
  | ECall (_, args, _) -> List.iter (walk_expr c tensors) args
  | _ -> ()

let rec walk_stmt c tensors s =
  match s with
  | SOut (idxs, e, loc) ->
    (* out indices unified with the ret dimensions *)
    (match Hashtbl.find_opt tensors "!ret" with
     | Some t ->
       List.iteri
         (fun i idx ->
           match base_var idx with
           | Some x when i < List.length t.dims ->
             (match List.nth t.dims i with
              | DVar v -> link c x v
              | DLit n -> set_value c x n (origin_of "return type" t) loc)
           | _ -> ())
         idxs
     | None -> ());
    walk_expr c tensors e
  | SLet (_, _, e, _) -> walk_expr c tensors e
  | SIf (_, a, b, _) ->
    List.iter (walk_stmt c tensors) a;
    List.iter (walk_stmt c tensors) b
  | _ -> ()

(* main pass : infers the shapes of all kernels *)
let run (env : Resolve.env) : unit =
  Hashtbl.iter
    (fun _name k ->
      let tensors = Hashtbl.create 8 in
      List.iter
        (fun (pn, pt, _) ->
          match pt with
          | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
            Hashtbl.replace tensors pn t
          | _ -> ())
        k.kparams;
      (match k.kret with
       | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) ->
         Hashtbl.replace tensors "!ret" t
       | _ -> ());
      let check_dims t =
        List.iter
          (fun d ->
            match d with
            | DVar v ->
              if not (List.mem v k.kwhere) then
                Error.raise_
                  (Error.mk ~code:Error.e_shape
                     ~msg:(Printf.sprintf "dimension `%s` missing from `where` clause of `%s`"
                             v k.kname)
                     ~loc:k.kloc
                     ~hints:[Printf.sprintf "declare `%s : Nat` in the where clause" v] ())
            | DLit _ -> ())
          t.dims
      in
      List.iter (fun (_, pt, _) ->
          match pt with
          | TTensor t | TBorrow (TTensor t) | TOwned (TTensor t) -> check_dims t
          | _ -> ()) k.kparams;
      let c = {
        parent = Hashtbl.create 16;
        values = Hashtbl.create 16;
        where_vars = k.kwhere;
      } in
      List.iter (fun w -> Hashtbl.replace c.parent w w) k.kwhere;
      List.iter (walk_stmt c tensors) k.kbody)
    env.kernels
