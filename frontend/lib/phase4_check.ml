(* Phase 4 checks :
   - E-MACRO-001    : macro call with an arity different from the definition
                      (the expansion leaves the call intact when the arity does not fit) ;
   - E-COMPTIME-001 : impure `comptime` fn (effects other than Pure) or calling
                      a non-comptime fn (compile-time evaluation impossible) ;
   - E-UNSAFE-001   : empty `unsafe` block (no operation justifying the block) ;
   - E-WASM-001     : fn marked ! {Wasm} impure or with non-scalar types
                      (not exportable to wasm32). *)

open Ast

let e_macro    = "E-MACRO-001"
let e_comptime = "E-COMPTIME-001"
let e_unsafe   = "E-UNSAFE-001"
let e_wasm     = "E-WASM-001"

let fail ~code ~msg ~loc ~hints =
  Error.raise_ (Error.mk ~code ~msg ~loc ~hints ())

(* --- collection of definitions ------------------------------------------- *)

type defs = {
  macro_arity : (string, int) Hashtbl.t;
  fn_comptime : (string, bool) Hashtbl.t;
  fn_names : (string, unit) Hashtbl.t;
}

let collect (items : item list) : defs =
  let d = {
    macro_arity = Hashtbl.create 8;
    fn_comptime = Hashtbl.create 16;
    fn_names = Hashtbl.create 16;
  } in
  List.iter
    (function
      | MnItem m -> Hashtbl.replace d.macro_arity m.mn_name (List.length m.mn_params)
      | FItem f ->
        Hashtbl.replace d.fn_comptime f.fname f.fcomptime;
        Hashtbl.replace d.fn_names f.fname ()
      | _ -> ())
    items;
  d

(* --- Phase 3 : traits / handlers / GPU ------------------------------------ *)

let e_handler = "E-HANDLER-001"
let e_trait1 = "E-TRAIT-001"
let e_trait2 = "E-TRAIT-002"
let e_gpu1 = "E-GPU-001"
let e_gpu2 = "E-GPU-002"

(* incomplete impl → E-TRAIT-001 *)
let check_impls (items : item list) : unit =
  let traits : (string, string list) Hashtbl.t = Hashtbl.create 8 in
  List.iter
    (function
      | TrItem tr -> Hashtbl.replace traits tr.trname
                          (List.map (fun m -> m.tmname) tr.trmethods)
      | _ -> ())
    items;
  List.iter
    (function
      | ImItem im ->
        (match Hashtbl.find_opt traits im.imtrait with
         | Some required ->
           let got = List.map (fun m -> m.tmname) im.immethods in
           let missing =
             List.filter (fun r -> not (List.mem r got)) required
           in
           if missing <> [] then
             (fail ~code:e_trait1
                ~msg:(Printf.sprintf "incomplete impl %s for %s : %s missing"
                        im.imtrait im.imfor
                        (String.concat ", " missing))
                ~loc:im.imloc
                ~hints:[Printf.sprintf "implement `%s` in the impl of %s"
                          (List.hd missing) im.imfor])
         | None -> ())
      | _ -> ())
    items

(* call of a bounded generic fn with a literal → E-TRAIT-002 *)
let check_trait_bounds (items : item list) : unit =
  let bounds : (string, unit) Hashtbl.t = Hashtbl.create 8 in
  List.iter
    (function
      | FItem f when List.exists (fun (_, bs) -> bs <> []) f.fgenerics ->
        Hashtbl.replace bounds f.fname ()
      | _ -> ())
    items;
  let rec walk (e : expr) : unit =
    match e with
    | ECall (name, args, l) when Hashtbl.mem bounds name ->
      if List.exists (function ELit (LInt _, _) -> true | _ -> false) args then
        (fail ~code:e_trait2
           ~msg:(Printf.sprintf "bound not satisfied : `%s` requires a type implementing the trait (int literal given)" name)
           ~loc:l
           ~hints:["pass a value of a type implementing the trait"])
      else List.iter walk args
    | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.iter walk args
    | EBin (_, a, b, _) -> walk a; walk b
    | EUn (_, a, _) -> walk a
    | EMethod (r, _, args, _) -> walk r; List.iter walk args
    | ESum { body; _ } -> walk body
    | _ -> ()
  in
  List.iter
    (function
      | FItem f -> List.iter (fun s -> match s with SExpr (e, _) -> walk e | _ -> ()) f.fbody
      | _ -> ())
    items

(* handler : arity = params of the op + resume → E-HANDLER-001 *)
let check_handlers (items : item list) : unit =
  let effects : (string, int) Hashtbl.t = Hashtbl.create 8 in
  List.iter
    (function
      | EfItem ef ->
        (match ef.efops with
         | op :: _ -> Hashtbl.replace effects ef.efname (List.length op.eoparams)
         | [] -> ())
      | _ -> ())
    items;
  List.iter
    (function
      | FItem f ->
        let rec go = function
          | [] -> ()
          | SHandle { harms; _ } :: r ->
            List.iter
              (fun (eff, ids, _) ->
                match Hashtbl.find_opt effects eff with
                | Some nparams when List.length ids <> nparams + 1 ->
                  (fail ~code:e_handler
                     ~msg:(Printf.sprintf "handler `%s` : arity %d, expected %d (op + resume)"
                             eff (List.length ids) (nparams + 1))
                     ~loc:f.floc
                     ~hints:[Printf.sprintf "add the `resume` parameter : fn(%s, resume)"
                               (String.concat ", " ids)])
                | _ -> ())
              harms;
            go r
          | _ :: r -> go r
        in
        go f.fbody
      | _ -> ())
    items

(* GPU : boundary required with shared → E-GPU-001 ; shared > 48 KB → E-GPU-002 *)
let check_gpu_scheds (items : item list) : unit =
  List.iter
    (function
      | SItem s when s.sfields <> [] ->
        let target =
          List.fold_left
            (fun acc f ->
              match f with FTarget (t, _) -> String.lowercase_ascii t | _ -> acc)
            "cpu" s.sfields
        in
        if target = "gpu" || target = "vulkan" || target = "cuda" then begin
          let shared =
            List.exists (function FShared (true, _) -> true | _ -> false) s.sfields
          in
          let tile =
            List.fold_left
              (fun acc f ->
                match f with FTile (TLit d, _) -> List.fold_left max acc d | _ -> acc)
              0 s.sfields
          in
          let has_boundary =
            List.exists (function FBoundary _ -> true | _ -> false) s.sfields
          in
          if shared && not has_boundary then
            (fail ~code:e_gpu1
               ~msg:(Printf.sprintf "GPU schedule `%s` : shared memory without boundary (clamp/zero_pad required)"
                       s.sname)
               ~loc:s.sloc
               ~hints:["add `boundary: clamp` to the GPU schedule"]);
          if shared && tile * tile * 4 > 48 * 1024 then
            (fail ~code:e_gpu2
               ~msg:(Printf.sprintf "GPU schedule `%s` : shared memory %d KB > 48 KB (tile %dx%d)"
                       s.sname (tile * tile * 4 / 1024) tile tile)
               ~loc:s.sloc
               ~hints:["reduce the tile (e.g. (64, 64)) or remove shared"])
        end
      | _ -> ())
    items

(* --- threads/async (Phase 4) --------------------------------------------- *)

let e_thread = "E-THREAD-001"
let e_async1 = "E-ASYNC-001"
let e_async2 = "E-ASYNC-002"

(* spawn of an unknown fn → E-THREAD-001 *)
let check_spawn (d : defs) (e : expr) : unit =
  match e with
  | ECall (("thread::spawn" | "std::thread::spawn"), [ EClosure (ECall (fn, _, l), _) ], _) ->
    if not (Hashtbl.mem d.fn_names fn) then
      (fail ~code:e_thread
         ~msg:(Printf.sprintf "thread::spawn : unknown fn `%s`" fn)
         ~loc:l
         ~hints:[Printf.sprintf "declare `fn %s` before the spawn" fn])
  | EOpCall (("thread" | "std::thread"), "spawn", [ EClosure (ECall (fn, _, l), _) ], _) ->
    if not (Hashtbl.mem d.fn_names fn) then
      (fail ~code:e_thread
         ~msg:(Printf.sprintf "thread::spawn : unknown fn `%s`" fn)
         ~loc:l
         ~hints:[Printf.sprintf "declare `fn %s` before the spawn" fn])
  | _ -> ()

(* await outside an asynchronous context → E-ASYNC-001 *)
let has_spawn (sts : stmt list) : bool =
  let rec expr_has e =
    match e with
    | ECall (("thread::spawn" | "std::thread::spawn"), _, _) -> true
    | EBin (_, a, b, _) -> expr_has a || expr_has b
    | EUn (_, a, _) -> expr_has a
    | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.exists expr_has args
    | EMethod (r, _, args, _) -> expr_has r || List.exists expr_has args
    | ESum { body; _ } -> expr_has body
    | _ -> false
  in
  let rec go = function
    | [] -> false
    | SExpr (e, _) :: r | SLet (_, _, e, _) :: r -> expr_has e || go r
    | SReturn (Some e, _) :: r -> expr_has e || go r
    | SIf (_, a, b, _) :: r -> go a || go b || go r
    | SWhile (_, bl, _) :: r | SLoop (bl, _) :: r | SUnsafe (bl, _) :: r ->
      go bl || go r
    | SHandle { hin; _ } :: r | SSchedHandle { hin; _ } :: r -> go hin || go r
    | _ :: r -> go r
  in
  go sts

(* send without a declared channel → E-ASYNC-002 *)
let has_channel (sts : stmt list) : bool =
  List.exists
    (fun s ->
      match s with
      | SLet (_, _, ECall (("channel::channel" | "std::sync::channel"), _, _), _) -> true
      | _ -> false)
    sts

(* --- walk of the expressions --------------------------------------------- *)

let rec check_expr (d : defs) (e : expr) : unit =
  check_spawn d e;
  match e with
  | ECall (("std::async::await" | "async::await" | "await"), _, l) ->
    fail ~code:e_async1
      ~msg:"`await` outside an asynchronous context : no spawned task in this fn"
      ~loc:l
      ~hints:["spawn a task with thread::spawn before awaiting"]
  | ECall (("channel::send" | "send"), _, l) ->
    fail ~code:e_async2
      ~msg:"`send` without a declared channel in this fn"
      ~loc:l
      ~hints:["declare a channel : `let ch = channel::channel()` before the send"]
  | ECall (name, args, l) ->
    (match Hashtbl.find_opt d.macro_arity name with
     | Some arity when List.length args <> arity ->
       (fail ~code:e_macro
         ~msg:(Printf.sprintf "macro `%s` called with %d argument(s), expected %d"
                 name (List.length args) arity)
         ~loc:l
         ~hints:[Printf.sprintf "use `%s(a, ...)` with exactly %d argument(s)"
                   name arity])
     | _ -> ());
    List.iter (check_expr d) args
  | EBin (_, a, b, _) -> check_expr d a; check_expr d b
  | EUn (_, a, _) -> check_expr d a
  | EMethod (r, _, args, _) -> check_expr d r; List.iter (check_expr d) args
  | EQuestion (q, _) -> check_expr d q
  | EStringify (a, _) -> check_expr d a
  | EPanic (msg, _) -> check_expr d msg
  | _ -> ()

let rec check_stmt (d : defs) (s : stmt) : unit =
  match s with
  | SExpr (e, _) -> check_expr d e
  | SLet (_, _, e, _) -> check_expr d e
  | SIf (c, a, b, _) ->
    check_expr d c;
    List.iter (check_stmt d) a;
    List.iter (check_stmt d) b
  | SWhile (c, bl, _) ->
    check_expr d c;
    List.iter (check_stmt d) bl
  | SLoop (bl, _) -> List.iter (check_stmt d) bl
  | SReturn (e, _) -> (match e with Some e -> check_expr d e | None -> ())
  | SMatch (scrut, arms, _) ->
    check_expr d scrut;
    List.iter (fun (_, bl, _) -> List.iter (check_stmt d) bl) arms
  | SHandle h ->
    List.iter (fun (_, _, bl) -> List.iter (check_stmt d) bl) h.harms;
    List.iter (check_stmt d) h.hin
  | SUnsafe (bl, l) ->
    if bl = [] then
      (fail ~code:e_unsafe
         ~msg:"empty `unsafe` block : no operation justifies it"
         ~loc:l
         ~hints:["remove the block, or put the relevant low-level operation in it"]);
    List.iter (check_stmt d) bl
  | _ -> ()

(* --- per-fn rules ------------------------------------------------------- *)

let is_pure (effs : eff list) : bool =
  List.for_all (function Pure | Custom _ -> true | _ -> false) effs

let is_wasm_eff (e : eff) : bool =
  match e with Custom s -> String.lowercase_ascii s = "wasm" | _ -> false

let rec wasm_type_ok (t : t) : bool =
  match t with
  | TScalar _ | TUnit -> true
  | TOwned x | TBorrow x | TMut x -> wasm_type_ok x
  | _ -> false

let check_fn (d : defs) (f : fn) : unit =
  (* body *)
  List.iter (check_stmt d) f.fbody;
  (* async : await without spawn → E-ASYNC-001 ; send without channel → E-ASYNC-002 *)
  let walk (sts : stmt list) : unit =
    List.iter
      (fun s ->
        match s with
        | SExpr (ECall (("std::async::await" | "async::await" | "await"), _, l), _) ->
          if not (has_spawn f.fbody) then
            (fail ~code:e_async1
               ~msg:"`await` outside an asynchronous context : no spawned task in this fn"
               ~loc:l
               ~hints:["spawn a task with thread::spawn before awaiting"])
        | SExpr (ECall (("channel::send" | "send"), _, l), _) ->
          if not (has_channel f.fbody) then
            (fail ~code:e_async2
               ~msg:"`send` without a declared channel in this fn"
               ~loc:l
               ~hints:["declare a channel : `let ch = channel::channel()` before the send"])
        | _ -> ())
      sts
  in
  walk f.fbody;
  (* comptime : purity + comptime calls only *)
  if f.fcomptime then begin
    if not (is_pure f.feffects) then
      (fail ~code:e_comptime
         ~msg:(Printf.sprintf "impure comptime fn `%s` : compile-time \
                evaluation requires Pure effects" f.fname)
         ~loc:f.floc
         ~hints:["remove the effects (IO, Alloc, ...) from the comptime fn"]);
    let rec calls st =
      match st with
      | SExpr (ECall (name, _, l), _) ->
        (match Hashtbl.find_opt d.fn_comptime name with
         | Some false ->
           (fail ~code:e_comptime
              ~msg:(Printf.sprintf "comptime fn `%s` calls `%s` which is not \
                     comptime" f.fname name)
              ~loc:l
              ~hints:[Printf.sprintf "mark `%s` with `comptime fn`" name])
         | _ -> ())
      | SIf (_, a, b, _) -> List.iter calls a; List.iter calls b
      | SWhile (_, bl, _) -> List.iter calls bl
      | SLoop (bl, _) -> List.iter calls bl
      | SUnsafe (bl, _) -> List.iter calls bl
      | _ -> ()
    in
    List.iter calls f.fbody
  end;
  (* wasm : purity + scalars *)
  if List.exists is_wasm_eff f.feffects then begin
    if not (is_pure (List.filter (fun e -> not (is_wasm_eff e)) f.feffects)) then
      (fail ~code:e_wasm
         ~msg:(Printf.sprintf "impure wasm fn `%s` : the wasm32 target accepts \
                only pure fns" f.fname)
         ~loc:f.floc
         ~hints:["remove the non-Pure effects from the exported fn"]);
    List.iter
      (fun (pn, t, _, l) ->
        if not (wasm_type_ok t) then
          (fail ~code:e_wasm
             ~msg:(Printf.sprintf "wasm fn `%s` : parameter `%s` of non-\
                    scalar type" f.fname pn)
             ~loc:l
             ~hints:["wasm fns only accept scalars (i32, usize, \
                     bool, ...)"]))
      f.fparams;
    (match f.fret with
     | Some rt when not (wasm_type_ok rt) ->
       (fail ~code:e_wasm
          ~msg:(Printf.sprintf "wasm fn `%s` : non-scalar return type" f.fname)
          ~loc:f.floc
          ~hints:["wasm fns only return scalars"])
     | _ -> ())
  end

(* --- attributs #[...] (Phase 4 §1.9) -------------------------------------- *)

let known_attr n =
  List.mem n [ "inline"; "deprecated"; "test"; "bench"; "should_panic"; "cfg" ]

let inline_args_ok = function
  | Some [ Ast.ArgId ("always" | "never") ] -> true
  | Some [] | None -> true
  | _ -> false

(* cfg(target_os = "linux") satisfied under linux ; target_os = "macos"/"windows"
   not satisfied -> the declaration is removed from the tir ; feature = always true *)
let cfg_satisfied (args : Ast.attr_arg list option) : bool =
  match args with
  | Some args ->
    List.for_all
      (function
        | Ast.ArgKV ("target_os", os) -> String.lowercase_ascii os = "linux"
        | _ -> true)
      args
  | None -> true

let check_attrs (env : Resolve.env) : unit =
  (* E-ATTR-001 : unknown attribute / invalid argument *)
  Hashtbl.iter
    (fun _name attrs ->
      List.iter
        (fun (a : Ast.attr) ->
          if not (known_attr a.aname) then
            (fail ~code:Error.e_attr1
                ~msg:(Printf.sprintf "unknown attribute `#%s`" a.aname)
                ~loc:a.aloc
                ~hints:[Printf.sprintf "supported attributes : inline, inline(always), \
                        inline(never), deprecated, test, bench, should_panic, cfg"]);
          if a.aname = "inline" && not (inline_args_ok a.aargs) then
            (fail ~code:Error.e_attr1
                ~msg:(Printf.sprintf "invalid argument for #[inline] : expected \
                       `always` or `never`")
                ~loc:a.aloc
                ~hints:["use #[inline], #[inline(always)] or #[inline(never)]"]))
        attrs)
    Ast.attr_table;
  (* cfg not satisfied -> the declaration is removed from the tir (documented) *)
  let fn_keep (f : fn) : bool =
    match Ast.attrs_of f.fname with
    | Some attrs ->
      let cfgs = List.filter (fun (a : Ast.attr) -> a.aname = "cfg") attrs in
      List.for_all (fun a -> cfg_satisfied a.aargs) cfgs
    | None -> true
  in
  let struct_keep (s : struct_decl) : bool =
    match Ast.attrs_of s.sdname with
    | Some attrs ->
      let cfgs = List.filter (fun (a : Ast.attr) -> a.aname = "cfg") attrs in
      List.for_all (fun a -> cfg_satisfied a.aargs) cfgs
    | None -> true
  in
  List.iter
    (function
      | FItem f -> if not (fn_keep f) then Hashtbl.remove env.fns f.fname
      | StItem s -> if not (struct_keep s) then Hashtbl.remove env.structs s.sdname
      | _ -> ())
    env.items;
  let items =
    List.filter
      (function FItem f -> fn_keep f | StItem s -> struct_keep s | _ -> true)
      env.items
  in
  (* #[test] : the fn is kept in the tir with the `test__` prefix *)
  let rename_test (f : fn) : fn =
    match Ast.attrs_of f.fname with
    | Some attrs when List.exists (fun (a : Ast.attr) -> a.aname = "test") attrs ->
      let nf = { f with fname = "test__" ^ f.fname } in
      Hashtbl.remove env.fns f.fname;
      Hashtbl.replace env.fns nf.fname nf;
      nf
    | _ -> f
  in
  let items =
    List.map (function FItem f -> FItem (rename_test f) | it -> it) items
  in
  env.items <- items;
  (* #[deprecated("msg")] : warning at the call *)
  let deprecated = Hashtbl.create 8 in
  List.iter
    (function
      | FItem f ->
        (match Ast.attrs_of f.fname with
         | Some attrs when List.exists (fun (a : Ast.attr) -> a.aname = "deprecated") attrs ->
           Hashtbl.replace deprecated f.fname ()
         | _ -> ())
      | _ -> ())
    items;
  if Hashtbl.length deprecated > 0 then begin
    let rec ge (e : expr) =
      match e with
      | ECall (name, args, _) ->
        if Hashtbl.mem deprecated name then
          Printf.eprintf "warning: `%s` is deprecated\n" name;
        List.iter ge args
      | EOpCall (_, _, args, _) -> List.iter ge args
      | EBin (_, a, b, _) -> ge a; ge b
      | EUn (_, a, _) -> ge a
      | EMethod (r, _, args, _) -> ge r; List.iter ge args
      | ESum { body; _ } -> ge body
      | _ -> ()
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
    List.iter
      (function
        | FItem f when not (Hashtbl.mem deprecated f.fname) -> List.iter gs f.fbody
        | _ -> ())
      items
  end

(* --- generic walks -------------------------------------------------------- *)

let rec iter_expr (f : expr -> unit) (e : expr) : unit =
  f e;
  match e with
  | ECall (_, args, _) | EOpCall (_, _, args, _) -> List.iter (iter_expr f) args
  | EBin (_, a, b, _) | EPow (a, b, _) | EPipe (a, b, _) | ETiles (a, b, _) ->
    iter_expr f a; iter_expr f b
  | EUn (_, a, _) | EQuestion (a, _) | EFail (a, _) | ERef (a, _, _) | EDeref (a, _)
  | ECast (_, a, _) | EOk (a, _) | EErr (a, _) | ESome (a, _) | EStringify (a, _) ->
    iter_expr f a
  | EMethod (r, _, args, _) -> iter_expr f r; List.iter (iter_expr f) args
  | ESum { body; _ } | EFold { body; _ } -> iter_expr f body
  | EMatch (_, arms, _) -> List.iter (fun (_, b, _) -> iter_expr f b) arms
  | EVed (es, _) | ETuple (es, _) -> List.iter (iter_expr f) es
  | EPanic (msg, _) -> iter_expr f msg
  | ESchedPipe (a, _, args, _) -> iter_expr f a; List.iter (iter_expr f) args
  | ESchedComb (_, a, b, _) -> iter_expr f a; iter_expr f b
  | _ -> ()

let rec iter_stmt (fe : expr -> unit) (fs : stmt -> unit) (s : stmt) : unit =
  fs s;
  match s with
  | SExpr (e, _) | SLet (_, _, e, _) | SAssign (_, e, _) | SConst (_, e, _)
  | SReturn (Some e, _) -> iter_expr fe e
  | SOut (_, e, _) -> iter_expr fe e
  | SIf (c, a, b, _) ->
    iter_expr fe c; List.iter (iter_stmt fe fs) a; List.iter (iter_stmt fe fs) b
  | SWhile (c, b, _) -> iter_expr fe c; List.iter (iter_stmt fe fs) b
  | SLoop (b, _) | SForIn (_, _, b, _) -> List.iter (iter_stmt fe fs) b
  | SMatch (scrut, arms, _) ->
    iter_expr fe scrut; List.iter (fun (_, b, _) -> List.iter (iter_stmt fe fs) b) arms
  | SHandle { harms; hin; _ } ->
    List.iter (fun (_, _, b) -> List.iter (iter_stmt fe fs) b) harms;
    List.iter (iter_stmt fe fs) hin
  | SSchedHandle { hscrut; hsched; hin; _ } ->
    iter_expr fe hscrut; iter_expr fe hsched; List.iter (iter_stmt fe fs) hin
  | SUnsafe (b, _) -> List.iter (iter_stmt fe fs) b
  | _ -> ()

(* qualified module call : import alias, `use` alias, or mangled inline mod *)
let is_module_call (env : Resolve.env) (m : string) (f : string) : bool =
  Hashtbl.mem env.fns (m ^ "__" ^ f)
  || Hashtbl.mem env.aliases m
  || List.exists
       (function
         | IItem (p, _, _) -> Filename.remove_extension (Filename.basename p) = m
         | _ -> false)
       env.items

(* --- E-EFFECT-001 : effect called without a declaration ------------------- *)

let check_effect_calls (env : Resolve.env) : unit =
  let rec ge (e : expr) : unit =
    match e with
    | EOpCall (m, f2, args, loc) ->
      let std_modules =
        [ "io"; "fs"; "math"; "str"; "time"; "random"; "app"; "json";
          "http"; "net"; "canvas"; "String"; "collections"; "env";
          "process"; "Instant"; "thread"; "Threads" ] in
      if not (Hashtbl.mem env.effects m) && not (is_module_call env m f2)
         && not (List.mem m std_modules) then
        (Error.raise_
           (Error.mk ~code:Error.e_effect
              ~msg:(Printf.sprintf "effect `%s` called but not declared" m)
              ~loc
              ~expected:(Some (Printf.sprintf "`effect %s { ... }`" m, "effect declaration"))
              ~found:(Some (Printf.sprintf "%s::%s" m f2, "effect call"))
              ~hints:[Printf.sprintf "declare `effect %s` before the call" m] ()));
      List.iter ge args
    | ECall (_, args, _) -> List.iter ge args
    | EBin (_, a, b, _) -> ge a; ge b
    | EUn (_, a, _) -> ge a
    | EMethod (r, _, args, _) -> ge r; List.iter ge args
    | ESum { body; _ } -> ge body
    | _ -> ()
  in
  List.iter
    (function
      | FItem f -> List.iter (fun s -> iter_stmt ge (fun _ -> ()) s) f.fbody
      | CItem c -> ge c.cvalue
      | _ -> ())
    env.items

(* --- E-EFFECT-002 : effect used but missing from the signature ------------- *)

let is_gen_fn (name : string) : bool =
  String.contains name '_'
  && String.length name > 2
  && String.exists (fun c -> c = '_') (String.sub name 1 (String.length name - 1))
  && name <> "main"

let check_effect_signatures (env : Resolve.env) : unit =
  let ctx = { Effects.kernels = env.kernels; fns = env.fns } in
  Hashtbl.iter
    (fun _name f ->
      if not (is_gen_fn f.fname) then begin
        let required =
          List.filter
            (fun e ->
              match e with
              | Custom name -> not (List.mem name (Effects.handled_effects f.fbody))
              | _ -> false)
            (List.concat (List.map (Effects.stmt_effs ctx) f.fbody))
        in
        let declared = if f.feffects = [ Pure ] then [] else f.feffects in
        List.iter
          (fun e ->
            match e with
            | Custom name when Hashtbl.mem env.effects name
                               && not (List.mem e (Pure :: declared)) ->
              Error.raise_
                (Error.mk ~code:Error.e_effect2
                   ~msg:(Printf.sprintf
                           "effect `%s` used but missing from the signature of `%s`"
                           name f.fname)
                   ~loc:f.floc
                   ~expected:(Some
                                (String.concat ", "
                                   (List.map Effects.string_of_eff (e :: declared)),
                                 "effects clause of the fn"))
                   ~found:(Some (name, "effect required by the body"))
                   ~hints:[Printf.sprintf "declare `fn %s ! { ..., %s }`"
                             f.fname (Effects.string_of_eff e)] ())
            | _ -> ())
          (List.sort_uniq compare required)
      end)
    env.fns

(* --- E-EFFECT-003 : handler for an effect never raised --------------------- *)

let raised_in (env : Resolve.env) (eff : string) (stmts : stmt list) : bool =
  let found = ref false in
  let rec ge (e : expr) =
    if not !found then
      match e with
      | EOpCall (m, _, _, _) -> if m = eff then found := true
      | ECall (name, args, _) ->
        (match Hashtbl.find_opt env.fns name with
         | Some f -> if List.mem (Custom eff) f.feffects then found := true
         | None -> ());
        List.iter ge args
      | EBin (_, a, b, _) -> ge a; ge b
      | EUn (_, a, _) -> ge a
      | EMethod (r, _, args, _) -> ge r; List.iter ge args
      | ESum { body; _ } -> ge body
      | _ -> ()
  in
  List.iter (fun s -> iter_stmt ge (fun _ -> ()) s) stmts;
  !found

let check_handler_effects (env : Resolve.env) : unit =
  List.iter
    (function
      | FItem f ->
        let rec gs (s : stmt) : unit =
          match s with
          | SHandle { harms; hin; _ } ->
            List.iter
              (fun (eff, _, _) ->
                (* the effect may also be raised indirectly : any fn of
                   the unit that declares it in its signature (e.g. fetch_data
                   ! {Retry} called in the in block) *)
                let raiseable =
                  Hashtbl.fold
                    (fun _ fd acc ->
                      acc || List.exists (fun e -> e = Custom eff) fd.feffects)
                    env.fns false
                in
                if Hashtbl.mem env.effects eff
                   && not (raised_in env eff hin)
                   && not raiseable then
                  (fail ~code:Error.e_effect3
                      ~msg:(Printf.sprintf
                              "handler for the effect `%s` : no `raise` of `%s` in the block"
                              eff eff)
                      ~loc:f.floc
                      ~hints:[Printf.sprintf "either the effect `%s` is never raised in the block, \
                              or the handler is useless" eff]))
              harms;
            List.iter gs hin
          | _ -> ()
        in
        List.iter gs f.fbody
      | _ -> ())
    env.items

(* --- E-EFFECT-004 : resumption hors handler ------------------------------- *)

let check_resume_scope (env : Resolve.env) : unit =
  List.iter
    (function
      | FItem f ->
        let rec gs (in_handler : bool) (s : stmt) : unit =
          match s with
          | SExpr (ECall (("resume" | "abort"), _, l), _) ->
            if not in_handler then
              (fail ~code:Error.e_effect4
                  ~msg:"`resume` (or `abort`) used outside an effect handler"
                  ~loc:l
                  ~hints:["resume/abort are only valid in the body of a \
                          `handle ... with` handler"])
          | SHandle { harms; hin; _ } ->
            List.iter (fun (_, _, b) -> List.iter (gs true) b) harms;
            List.iter (gs false) hin
          | SIf (_, a, b, _) -> List.iter (gs in_handler) a; List.iter (gs in_handler) b
          | SWhile (_, b, _) -> List.iter (gs in_handler) b
          | SLoop (b, _) | SForIn (_, _, b, _) | SUnsafe (b, _) ->
            List.iter (gs in_handler) b
          | SMatch (_, arms, _) ->
            List.iter (fun (_, b, _) -> List.iter (gs in_handler) b) arms
          | _ -> ()
        in
        List.iter (gs false) f.fbody
      | _ -> ())
    env.items

(* --- E-OWN-005 : double mutable borrow in the same call ------------------- *)

let check_double_mut_call (env : Resolve.env) : unit =
  let ge (e : expr) : unit =
    match e with
    | ECall (_, args, loc) | EOpCall (_, _, args, loc) ->
      let muts =
        List.filter_map
          (function ERef (EVar (x, _), true, _) -> Some x | _ -> None)
          args
      in
      let seen = Hashtbl.create 8 in
      List.iter
        (fun x ->
          if Hashtbl.mem seen x then
            (Error.raise_
               (Error.mk ~code:Error.e_own5
                  ~msg:(Printf.sprintf
                          "double mutable borrow : `%s` is passed `&mut` twice \
                          in the same call" x)
                  ~loc
                  ~expected:(Some ("1 mutable borrow", "exclusivity rule"))
                  ~found:(Some (Printf.sprintf "2 `&mut %s`" x, "arguments of the same call"))
                  ~hints:[Printf.sprintf "do not pass `&mut %s` more than once per call" x] ()))
          else Hashtbl.replace seen x ())
        muts
    | _ -> ()
  in
  List.iter
    (function
      | FItem f -> List.iter (fun s -> iter_stmt ge (fun _ -> ()) s) f.fbody
      | _ -> ())
    env.items

(* --- E-SHAPE-003 / E-SHAPE-004 ------------------------------------------- *)

let tensor_dims_of (t : t) : dim list option =
  match t with
  | TTensor x | TBorrow (TTensor x) | TOwned (TTensor x) -> Some x.dims
  | _ -> None

let all_lit (dims : dim list) : bool =
  List.for_all (function DLit _ -> true | DVar _ -> false) dims

let check_shape_limits (env : Resolve.env) : unit =
  (* E-SHAPE-004 : rang > limite (6D) *)
  Hashtbl.iter
    (fun _name k ->
      List.iter
        (fun (_, pt, _) ->
          match tensor_dims_of pt with
          | Some dims when List.length dims > 6 ->
            (Error.raise_
               (Error.mk ~code:Error.e_shape4
                  ~msg:(Printf.sprintf "rank %d > limit : tensors support at \
                          most 6 dimensions (kernel `%s`)"
                          (List.length dims) k.kname)
                  ~loc:k.kloc
                  ~expected:(Some ("rank <= 6", "compiler limit"))
                  ~found:(Some (Printf.sprintf "rank %d" (List.length dims),
                            "declared parameter"))
                  ~hints:["reduce the number of dimensions of the tensor"] ()))
          | _ -> ())
        k.kparams;
      (match tensor_dims_of k.kret with
       | Some dims when List.length dims > 6 ->
         (Error.raise_
            (Error.mk ~code:Error.e_shape4
               ~msg:(Printf.sprintf "rank %d > limit : tensors support at most \
                       6 dimensions (kernel `%s`)"
                       (List.length dims) k.kname)
               ~loc:k.kloc
               ~expected:(Some ("rank <= 6", "compiler limit"))
               ~found:(Some (Printf.sprintf "rank %d" (List.length dims), "return type"))
               ~hints:["reduce the number of dimensions of the tensor"] ()))
       | _ -> ());
      (* E-SHAPE-003 : broadcasting incompatible between explicit shapes *)
      let tmap = Hashtbl.create 8 in
      List.iter
        (fun (pn, pt, _) ->
          match tensor_dims_of pt with
          | Some dims -> Hashtbl.replace tmap pn dims
          | None -> ())
        k.kparams;
      let broadcast_ok d1 d2 =
        (match d1, d2 with
         | DLit a, DLit b -> a = b || a = 1 || b = 1
         | _ -> true)
      in
      let ge (e : expr) : unit =
        match e with
        | EBin ((Add | Sub | Mul | Div), EIndex (n1, _, _), EIndex (n2, _, _), loc)
          when n1 <> n2 ->
          (match Hashtbl.find_opt tmap n1, Hashtbl.find_opt tmap n2 with
           | Some d1, Some d2 when all_lit d1 && all_lit d2 ->
             (* right alignment (numpy semantics) *)
             let a = List.rev d1 and b = List.rev d2 in
             let n = max (List.length a) (List.length b) in
             let pad l = l @ List.init (n - List.length l) (fun _ -> DLit 1) in
             let a = pad a and b = pad b in
             if not (List.for_all2 broadcast_ok a b) then
               (Error.raise_
                  (Error.mk ~code:Error.e_shape3
                     ~msg:(Printf.sprintf
                             "broadcasting incompatible : `%s` %s vs `%s` %s"
                             n1 (dims_to_string d1) n2 (dims_to_string d2))
                     ~loc
                     ~expected:(Some (dims_to_string d2, Printf.sprintf "shape of `%s`" n2))
                     ~found:(Some (dims_to_string d1, Printf.sprintf "shape of `%s`" n1))
                     ~hints:["two explicit shapes are broadcastable if every \
                             pair of dimensions (right-aligned) is equal or is 1"] ()))
           | _ -> ())
        | _ -> ()
      in
      List.iter (fun s -> iter_stmt ge (fun _ -> ()) s) k.kbody)
    env.kernels

(* --- E-SCHED-003 : tile > problem dimensions ------------------------------- *)

let check_sched_tiles (env : Resolve.env) : unit =
  Hashtbl.iter
    (fun _sname s ->
      match Hashtbl.find_opt env.kernels s.sname with
      | None -> ()
      | Some k ->
        let ret_dims = tensor_dims_of k.kret in
        List.iter
          (function
            | FTile (TLit dims, loc) ->
              (match ret_dims with
               | Some rd ->
                 List.iteri
                   (fun i td ->
                     if i < List.length rd then
                       match List.nth rd i with
                       | DLit n when td > n ->
                         (Error.raise_
                            (Error.mk ~code:Error.e_sched3
                               ~msg:(Printf.sprintf
                                       "tile %d > problem dimension %d (kernel `%s`, \
                                       axis %d)"
                                       td n s.sname i)
                               ~loc
                               ~expected:(Some (Printf.sprintf "tile <= %d" n,
                                            Printf.sprintf "dimension %d of the kernel" i))
                               ~found:(Some (string_of_int td, "declared tile"))
                               ~hints:[Printf.sprintf "reduce the tile below %d or increase \
                                       the problem size" n] ()))
                       | _ -> ()
                     else ())
                   dims
               | None -> ())
            | _ -> ())
          s.sfields)
    env.schedules

(* --- E-PIPE-003 : stage without a tensorial output type -------------------- *)

let check_pipeline_stages (env : Resolve.env) : unit =
  Hashtbl.iter
    (fun _pname p ->
      List.iter
        (fun stg ->
          match Hashtbl.find_opt env.kernels stg with
          | Some k ->
            (match k.kret with
             | TTensor _ | TBorrow (TTensor _) | TOwned (TTensor _) -> ()
             | _ ->
               (Error.raise_
                  (Error.mk ~code:Error.e_pipe3
                     ~msg:(Printf.sprintf
                             "stage `%s` of the pipeline `%s` without a tensorial \
                             output type (return %s)"
                             stg p.pname (ty_to_string k.kret))
                     ~loc:p.ploc
                     ~expected:(Some ("Tensor<...>", "output of the stage"))
                     ~found:(Some (ty_to_string k.kret, "return type of the kernel"))
                     ~hints:["every stage of a pipeline must produce a Tensor"] ())))
          | None -> ())
        p.pstages)
    env.pipelines

(* --- E-THREAD-002 : join of a non-spawned thread / double join ------------- *)

let is_spawn_call (e : expr) : bool =
  match e with
  | EOpCall ("thread", "spawn", _, _) | EOpCall ("std::thread", "spawn", _, _) -> true
  | ECall (("thread::spawn" | "std::thread::spawn" | "tessel_thread_spawn"), _, _) -> true
  | _ -> false

let check_thread_joins (env : Resolve.env) : unit =
  List.iter
    (function
      | FItem f ->
        let spawned = Hashtbl.create 8 in
        let joined = Hashtbl.create 8 in
        let ge (e : expr) : unit =
          match e with
          | EMethod (EVar (h, _), "join", _, loc) ->
            if not (Hashtbl.mem spawned h) then
              (Error.raise_
                 (Error.mk ~code:Error.e_thread2
                    ~msg:(Printf.sprintf "join of a non-spawned thread : `%s`" h)
                    ~loc
                    ~expected:(Some ("handle of thread::spawn", "receiver of join"))
                    ~found:(Some (h, "non-spawned variable"))
                    ~hints:[Printf.sprintf "spawn first : `let %s = thread::spawn(|| ...)`" h] ()))
            else if Hashtbl.mem joined h then
              (Error.raise_
                 (Error.mk ~code:Error.e_thread2
                    ~msg:(Printf.sprintf "double join of `%s` : the thread is already \
                            awaited" h)
                    ~loc
                    ~expected:(Some ("1 join", "a thread finishes only once"))
                    ~found:(Some ("2nd join", Printf.sprintf "`%s.join()`" h))
                    ~hints:[Printf.sprintf "store the result of the first join of `%s`" h] ())
              )
            else Hashtbl.replace joined h ()
          | _ -> ()
        in
        let gs (s : stmt) : unit =
          match s with
          | SLet (h, _, rhs, _) when is_spawn_call rhs -> Hashtbl.replace spawned h ()
          | _ -> ()
        in
        List.iter (fun s -> iter_stmt ge gs s) f.fbody
      | _ -> ())
    env.items

(* --- E-ASYNC-003 : await dans un kernel (code device) ---------------------- *)

let check_kernel_await (env : Resolve.env) : unit =
  Hashtbl.iter
    (fun _name k ->
      let ge (e : expr) : unit =
        match e with
        | ECall (("await" | "async::await" | "std::async::await"), _, loc) ->
          (Error.raise_
             (Error.mk ~code:Error.e_async3
                ~msg:(Printf.sprintf "`await` outside async : the kernels `%s` execute \
                        on the device and cannot await a host task"
                        k.kname)
                ~loc
                ~expected:(Some ("pure computation", "kernel body"))
                ~found:(Some ("await", "awaiting a host task"))
                ~hints:["move the await into an async host fn"] ()))
        | _ -> ()
      in
      List.iter (fun s -> iter_stmt ge (fun _ -> ()) s) k.kbody)
    env.kernels

let check_extra (env : Resolve.env) : unit =
  check_effect_calls env;
  check_effect_signatures env;
  check_handler_effects env;
  check_resume_scope env;
  check_double_mut_call env;
  check_shape_limits env;
  check_sched_tiles env;
  check_pipeline_stages env;
  check_thread_joins env;
  check_kernel_await env

let run (env : Resolve.env) : unit =
  check_attrs env;
  let d = collect env.items in
  List.iter
    (function
      | FItem f -> check_fn d f
      | CItem c -> check_expr d c.cvalue
      | _ -> ())
    env.items;
  (* Phase 3 : traits / handlers / GPU *)
  check_impls env.items;
  check_trait_bounds env.items;
  check_handlers env.items;
  check_gpu_scheds env.items;
  check_extra env;
  Module_check.run env
