(* Phase 5 R3 : schedule inference — walks fns in order,
   collects the `let s = <schedule>` and resolves the
   `handle kernel(...) with s in { ... }` into an effective schedule.
   R3-bis : schedules passed as fn ARGUMENTS (`fn run_with(s: Schedule)`
   with `matmul(A, B) with sched` in the body) — each call site
   `run_with(sv)` specializes the fn with the evaluated schedule value `sv`
   and binds the kernels used via `with sched` in that body.
   Kernels that already have a declared schedule are not overwritten. *)

open Ast

open Schedule_value

let is_sched_ty (t : t) : bool =
  match t with TSched | TNamed "Schedule" -> true | _ -> false

(* local table of a fn : let s = <schedule expr> → srec *)
let local_of (f : fn) : (string, srec) Hashtbl.t =
  let local : (string, srec) Hashtbl.t = Hashtbl.create 8 in
  let rec go sts =
    List.iter
      (fun s ->
        match s with
        | SLet (v, _, rhs, _) ->
          (match eval local rhs with
           | Some r -> Hashtbl.replace local v r
           | None -> ())
        | SIf (_, a, b, _) -> go a; go b
        | SWhile (_, bl, _) -> go bl
        | SLoop (bl, _) -> go bl
        | SUnsafe (bl, _) -> go bl
        | SHandle { hin; _ } | SSchedHandle { hin; _ } -> go hin
        | _ -> ())
      sts
  in
  go f.fbody;
  local

(* recursive collection of the calls (name, args) of a fn body *)
let calls_of (sts : stmt list) (out : (string * expr list) list ref) : unit =
  let rec go_e e =
    match e with
    | ECall (name, args, _) -> out := (name, args) :: !out; List.iter go_e args
    | EBin (_, a, b, _) -> go_e a; go_e b
    | EUn (_, a, _) -> go_e a
    | EMethod (r, _, args, _) -> go_e r; List.iter go_e args
    | ESum { body; _ } -> go_e body
    | ESchedPipe (s, _, args, _) -> go_e s; List.iter go_e args
    | ESchedComb (_, a, b, _) -> go_e a; go_e b
    | EVed (es, _) -> List.iter go_e es
    | ETuple (es, _) -> List.iter go_e es
    | _ -> ()
  in
  let rec go_s s =
    match s with
    | SExpr (e, _) | SOut (_, e, _) -> go_e e
    | SLet (_, _, e, _) | SAssign (_, e, _) -> go_e e
    | SIf (c, a, b, _) -> go_e c; go_list a; go_list b
    | SWhile (c, bl, _) -> go_e c; go_list bl
    | SLoop (bl, _) -> go_list bl
    | SForIn (_, col, bl, _) -> go_e col; go_list bl
    | SMatch (scrut, arms, _) ->
      go_e scrut; List.iter (fun (_, bl, _) -> go_list bl) arms
    | SHandle { hin; _ } | SSchedHandle { hin; _ } -> go_list hin
    | SUnsafe (bl, _) -> go_list bl
    | SReturn (Some e, _) -> go_e e
    | _ -> ()
  and go_list l = List.iter go_s l in
  go_list sts

let infer_fns (env : Resolve.env) (items : item list) : (string * srec) list =
  let acc = ref [] in
  let add (kname : string) (r : srec) =
    if not (Hashtbl.mem env.schedules kname) then
      acc := (kname, r) :: !acc
  in
  (* pass 1 : `handle kernel(...) with s` where s is a local let/literal *)
  List.iter
    (function
      | FItem f ->
        let local = local_of f in
        let rec go sts =
          List.iter
            (fun s ->
              match s with
              | SSchedHandle { hscrut = ECall (kname, _, _); hsched; _ } ->
                (match eval local hsched with
                 | Some r -> add kname r
                 | None -> ())
              | SSchedHandle { hsched; _ } ->
                (* handled scrutinee not a call (rare) : the schedule is evaluated for nothing *)
                ignore (eval local hsched)
              | SIf (_, a, b, _) -> go a; go b
              | SWhile (_, bl, _) -> go bl
              | SLoop (bl, _) -> go bl
              | SUnsafe (bl, _) -> go bl
              | SHandle { hin; _ } -> go hin
              | _ -> ())
            sts
        in
        go f.fbody
      | _ -> ())
    items;
  (* pass 2 : fns with a Schedule parameter — specialization per call site.
     run_with(sv) : sv evaluated in the caller's context, then the
     `kernel(...) with <param>` of the run_with body are bound to sv. *)
  let sched_params (f : fn) : (string * int) list =
    let rec go i = function
      | [] -> []
      | (n, t, _, _) :: r ->
        (if is_sched_ty t then [ (n, i) ] else []) @ go (i + 1) r
    in
    go 0 f.fparams
  in
  let fns_with_sched =
    List.filter_map
      (function FItem f when sched_params f <> [] -> Some f | _ -> None)
      items
  in
  List.iter
    (fun (f : fn) ->
      let sp = sched_params f in
      let flocal = local_of f in
      let rec kernels_of sts =
        List.iter
          (fun s ->
            match s with
            | SSchedHandle { hscrut = ECall (kname, _, _); hsched; _ } ->
              (match eval flocal hsched with
               | Some r -> add kname r
               | None -> ())
            | SSchedHandle { hsched; _ } -> ignore (eval flocal hsched)
            | SIf (_, a, b, _) -> kernels_of a; kernels_of b
            | SWhile (_, bl, _) -> kernels_of bl
            | SLoop (bl, _) -> kernels_of bl
            | SUnsafe (bl, _) -> kernels_of bl
            | SHandle { hin; _ } -> kernels_of hin
            | _ -> ())
          sts
      in
      List.iter
        (function
          | FItem g ->
            let glocal = local_of g in
            let sites = ref [] in
            calls_of g.fbody sites;
            List.iter
              (fun (name, args) ->
                if name = f.fname && List.length args = List.length f.fparams
                then
                  List.iter
                    (fun (pname, pos) ->
                      match List.nth_opt args pos with
                      | Some a ->
                        (match eval glocal a with
                         | Some r ->
                           Hashtbl.replace flocal pname r;
                           kernels_of f.fbody
                         | None -> ())
                      | None -> ())
                    sp
                else ())
              !sites
          | _ -> ())
        items)
    fns_with_sched;
  List.rev !acc
