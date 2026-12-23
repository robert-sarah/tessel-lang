(* Module checking (Phase 3+) :
   - E-MOD-001 : visibility violated — call of a private fn of an imported
     module (`import "./x.tes" as m` then `m::private_fn()`) ;
   - E-MOD-002 : call cycle between modules — two fns of different
     modules call each other (a::f -> b::g -> a::f).
   The check is wired from Phase4_check.run (no modification of the
   driver bin/main.ml needed). *)

open Ast

let e_mod1 = "E-MOD-001"    (* visibility violated *)
let e_mod2 = "E-MOD-002"    (* call cycle between modules *)

let basename_noext p =
  Filename.remove_extension (Filename.basename p)

(* public/private fns of each imported module : alias -> (name, pub) list.
   Imports are registered by Resolve.merge in env.aliases as
   alias -> path of the .tes (IItems are filtered out of env.items). *)
let import_tables (env : Resolve.env) : (string, (string * bool) list) Hashtbl.t =
  let main_file =
    match env.main_fn with Some f -> f.floc.file | None -> ""
  in
  let dir = Resolve.dir_of main_file in
  let mods = Hashtbl.create 8 in
  Hashtbl.iter
    (fun alias path ->
      if alias <> "main" && Filename.check_suffix path ".tes" then begin
        let full = Resolve.norm_path (Filename.concat dir path) in
        if Sys.file_exists full then begin
          let sub = Parse_driver.parse_file full in
          let fns =
            List.filter_map
              (function FItem f -> Some (f.fname, f.fpub) | _ -> None)
              sub.items
          in
          Hashtbl.replace mods alias fns
        end
      end)
    env.aliases;
  mods

(* resolution of a qualified call : EOpCall(m, f) or ECall("m::f") *)
let split_qualified (e : expr) : (string * string * loc) option =
  match e with
  | EOpCall (m, f, _, loc) -> Some (m, f, loc)
  | ECall (name, _, loc) ->
    (match String.split_on_char ':' name with
     | [ m; f ] when m <> "" && f <> "" -> Some (m, f, loc)
     | _ -> None)
  | _ -> None

(* --- E-MOD-001 : visibility --------------------------------------------- *)

let check_visibility (env : Resolve.env) (mods : (string, (string * bool) list) Hashtbl.t) : unit =
  let check_expr (e : expr) : unit =
    match split_qualified e with
    | Some (m, f, loc) when not (String.contains f '_') ->
      (match Hashtbl.find_opt mods m with
       | Some fns ->
         (match List.assoc_opt f fns with
          | Some false ->
            Error.raise_
              (Error.mk ~code:e_mod1
                 ~msg:(Printf.sprintf
                         "visibility violated : `%s::%s` is a private fn of module `%s`"
                         m f m)
                 ~loc
                 ~expected:(Some ("public fn", Printf.sprintf "call from another module"))
                 ~found:(Some ("private fn", Printf.sprintf "`fn %s` (without `pub`) in %s.tes" f m))
                 ~hints:[Printf.sprintf "mark `pub fn %s` in %s.tes, or call a public fn"
                           f m] ())
          | _ -> ())
       | None -> ())
    | _ -> ()
  in
  let rec go_expr (e : expr) : unit =
    check_expr e;
    match e with
    | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.iter go_expr args
    | EBin (_, a, b, _) -> go_expr a; go_expr b
    | EUn (_, a, _) -> go_expr a
    | EMethod (r, _, args, _) -> go_expr r; List.iter go_expr args
    | ESum { body; _ } -> go_expr body
    | _ -> ()
  in
  let rec go_stmt (s : stmt) : unit =
    match s with
    | SExpr (e, _) | SLet (_, _, e, _) | SAssign (_, e, _) | SConst (_, e, _) ->
      go_expr e
    | SOut (_, e, _) -> go_expr e
    | SReturn (Some e, _) -> go_expr e
    | SIf (c, a, b, _) -> go_expr c; List.iter go_stmt a; List.iter go_stmt b
    | SWhile (c, b, _) -> go_expr c; List.iter go_stmt b
    | SLoop (b, _) | SForIn (_, _, b, _) -> List.iter go_stmt b
    | SMatch (scrut, arms, _) ->
      go_expr scrut;
      List.iter (fun (_, b, _) -> List.iter go_stmt b) arms
    | SHandle { harms; hin; _ } ->
      List.iter (fun (_, _, b) -> List.iter go_stmt b) harms;
      List.iter go_stmt hin
    | SSchedHandle { hin; _ } -> List.iter go_stmt hin
    | SUnsafe (b, _) -> List.iter go_stmt b
    | _ -> ()
  in
  List.iter
    (function FItem f -> List.iter go_stmt f.fbody | _ -> ())
    env.items

(* --- E-MOD-002 : call cycle between module fns --------------------------- *)

(* names of module fns (inline `mod x { ... }`, mangled x__f) *)
let mod_fn_names (env : Resolve.env) : (string, unit) Hashtbl.t =
  let t = Hashtbl.create 8 in
  Hashtbl.iter (fun k _ -> Hashtbl.replace t k ()) env.mod_pub;
  t

let check_call_cycles (env : Resolve.env) : unit =
  let is_mod_fn = mod_fn_names env in
  let edges : (string, string list) Hashtbl.t = Hashtbl.create 16 in
  let add_edge src dst =
    if src <> dst then begin
      let l = Hashtbl.find_opt edges src |> Option.value ~default:[] in
      if not (List.mem dst l) then Hashtbl.replace edges src (dst :: l)
    end
  in
  let callee e =
    match split_qualified e with
    | Some (m, f, _) ->
      let mangled = m ^ "__" ^ f in
      if Hashtbl.mem is_mod_fn mangled then Some mangled else None
    | None -> None
  in
  let targets_of (f : fn) : string list =
    let acc = ref [] in
    let rec ge (e : expr) =
      (match callee e with
       | Some dst -> if not (List.mem dst !acc) then acc := dst :: !acc
       | None -> ());
      (match e with
       | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.iter ge args
       | EBin (_, a, b, _) -> ge a; ge b
       | EUn (_, a, _) -> ge a
       | EMethod (r, _, args, _) -> ge r; List.iter ge args
       | ESum { body; _ } -> ge body
       | _ -> ())
    in
    let rec gs (s : stmt) =
      match s with
      | SExpr (e, _) | SLet (_, _, e, _) | SAssign (_, e, _) | SConst (_, e, _) -> ge e
      | SOut (_, e, _) -> ge e
      | SReturn (Some e, _) -> ge e
      | SIf (c, a, b, _) -> ge c; List.iter gs a; List.iter gs b
      | SWhile (c, b, _) -> ge c; List.iter gs b
      | SLoop (b, _) | SForIn (_, _, b, _) -> List.iter gs b
      | SMatch (scrut, arms, _) -> ge scrut; List.iter (fun (_, b, _) -> List.iter gs b) arms
      | SHandle { harms; hin; _ } ->
        List.iter (fun (_, _, b) -> List.iter gs b) harms; List.iter gs hin
      | SSchedHandle { hin; _ } -> List.iter gs hin
      | SUnsafe (b, _) -> List.iter gs b
      | _ -> ()
    in
    List.iter gs f.fbody;
    !acc
  in
  (* graph : module fn -> called module fns *)
  List.iter
    (function
      | FItem f when Hashtbl.mem is_mod_fn f.fname ->
        let tgts = targets_of f in
        List.iter (fun t -> add_edge f.fname t) tgts
      | _ -> ())
    env.items;
  (* DFS with cycle detection (length >= 2) *)
  let state : (string, int) Hashtbl.t = Hashtbl.create 16 in  (* 0=visited, 1=in stack *)
  let rec dfs node (path : string list) : unit =
    Hashtbl.replace state node 1;
    let l = Hashtbl.find_opt edges node |> Option.value ~default:[] in
    List.iter
      (fun dst ->
        match Hashtbl.find_opt state dst with
        | Some 1 ->
          (* cycle : dst is in the current stack *)
          if List.length path >= 1 && dst <> node then
            Error.raise_
              (Error.mk_at ~code:e_mod2
                 ~msg:(Printf.sprintf
                         "call cycle between modules : %s"
                         (String.concat " -> " (List.rev (dst :: path))))
                 ~file:""
                 ~line:1 ~col:1 ~end_line:1 ~end_col:1
                 ~hints:["reorganize the modules so the calls form an acyclic graph"] ())
        | Some 0 -> ()
        | _ -> dfs dst (node :: path))
      l;
    Hashtbl.replace state node 0
  in
  Hashtbl.iter
    (fun k _ ->
      if not (Hashtbl.mem state k) then dfs k [])
    is_mod_fn

let run (env : Resolve.env) : unit =
  let mods = import_tables env in
  check_visibility env mods;
  check_call_cycles env
