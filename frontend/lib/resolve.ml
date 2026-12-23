(* Name resolution : uniqueness of definitions, imports (recursive,
   with cycle detection), schedules attached to their kernel.
   Codes : E-IMPORT-001, E-IMPORT-002, E-PARSE-001, E-SCHED-001. *)

open Ast

type env = {
  kernels : (string, kernel) Hashtbl.t;
  schedules : (string, schedule) Hashtbl.t;
  tiles : (string, tile_decl) Hashtbl.t;
  pipelines : (string, pipeline) Hashtbl.t;
  fns : (string, fn) Hashtbl.t;
  structs : (string, struct_decl) Hashtbl.t;
  effects : (string, effect_decl) Hashtbl.t;
  traits : (string, trait_decl) Hashtbl.t;
  impls : (string, impl_decl list) Hashtbl.t;    (* trait -> impls *)
  method_map : (string * string, string * trait_method) Hashtbl.t; (* (type, m) -> mangled name *)
  mod_fns : (string, fn) Hashtbl.t;              (* module fns (mangled) *)
  mod_pub : (string, bool) Hashtbl.t;            (* mangled name -> pub *)
  aliases : (string, string) Hashtbl.t;          (* use x -> path::item *)
  main_fn : fn option;
  mutable items : item list;   (* merged items, resolved imports *)
}

let dir_of file =
  match String.rindex_opt file '/' with
  | Some i -> String.sub file 0 (i + 1)
  | None -> "./"

let has_tes_ext p =
  String.length p >= 4 && String.sub p (String.length p - 4) 4 = ".tes"

let norm_path p =
  let rec go s =
    if String.length s >= 2 && String.sub s 0 2 = "./"
    then go (String.sub s 2 (String.length s - 2))
    else s
  in
  go p
(* fusionne un programme (et ses imports) dans les tables *)
(* hoist the fns of an inline module with mod__fn mangling *)
let rec hoist_mod ~fns ~structs ~mod_pub ~hoisted (m : mod_decl) (prefix : string) =
  let base = if prefix = "" then m.mdname else prefix ^ "__" ^ m.mdname in
  List.iter
    (fun it ->
      match it with
      | FItem f ->
        let mangled = base ^ "__" ^ f.fname in
        let mf = { f with fname = mangled } in
        Hashtbl.replace fns mangled mf;
        Hashtbl.replace mod_pub mangled f.fpub;
        hoisted := FItem mf :: !hoisted
      | MItem sub -> hoist_mod ~fns ~structs ~mod_pub ~hoisted sub base
      | StItem st -> Hashtbl.replace structs (base ^ "__" ^ st.sdname) st
      | _ -> ())
    m.mditems

let rec merge ~file ~(visited : (string, unit) Hashtbl.t) ~(kernels : (string, kernel) Hashtbl.t)
  ~(pipelines : (string, pipeline) Hashtbl.t)
  ~(fns : (string, fn) Hashtbl.t)
  ~(structs : (string, struct_decl) Hashtbl.t)
  ~(effects : (string, effect_decl) Hashtbl.t)
  ~(traits : (string, trait_decl) Hashtbl.t)
  ~(impls : (string, impl_decl list) Hashtbl.t)
  ~(method_map : (string * string, string * trait_method) Hashtbl.t)
  ~(mod_fns : (string, fn) Hashtbl.t)
  ~(mod_pub : (string, bool) Hashtbl.t)
  ~(aliases : (string, string) Hashtbl.t)
    ~(schedules : (string, schedule) Hashtbl.t) ~(tiles : (string, tile_decl) Hashtbl.t)
    ~(all_items : item list ref)
    ~(main_fn : fn option ref)
    ~(hoisted : item list ref) (prog : program) =
  let add_kernel k =
    if Hashtbl.mem kernels k.kname then
      Error.raise_
        (Error.mk ~code:Error.e_parse
           ~msg:(Printf.sprintf "redefinition of kernel `%s`" k.kname)
           ~loc:k.kloc
           ~hints:[Printf.sprintf "a kernel named `%s` is already defined in this unit" k.kname] ())
    else Hashtbl.replace kernels k.kname k
  in
  let add_schedule s =
    if Hashtbl.mem schedules s.sname then
      Error.raise_
        (Error.mk ~code:Error.e_parse
           ~msg:(Printf.sprintf "redefinition of schedule `%s`" s.sname)
           ~loc:s.sloc
           ~hints:[Printf.sprintf "a schedule named `%s` is already defined in this unit" s.sname] ())
    else if not (Hashtbl.mem kernels s.sname) then
      Error.raise_
        (Error.mk ~code:Error.e_sched
           ~msg:(Printf.sprintf "schedule `%s` targets unknown kernel" s.sname)
           ~loc:s.sloc
           ~expected:(Some ("kernel", Printf.sprintf "`%s` must exist" s.sname))
           ~hints:[Printf.sprintf "no kernel named `%s` is defined in this unit" s.sname] ())
    else Hashtbl.replace schedules s.sname s
  in
  let add_tile t =
    if Hashtbl.mem tiles t.tname then
      Error.raise_
        (Error.mk ~code:Error.e_parse
           ~msg:(Printf.sprintf "redefinition of tile `%s`" t.tname)
           ~loc:t.tloc
           ~hints:[Printf.sprintf "a tile named `%s` is already defined in this unit" t.tname] ())
    else Hashtbl.replace tiles t.tname t
  in
  all_items := !all_items @ prog.items;
  List.iter
    (fun item ->
      match item with
      | MnItem _ -> ()
      | IItem (path, alias, loc) ->
        let full = norm_path (Filename.concat (dir_of file) path) in
        if not (has_tes_ext path) then
          Error.raise_
            (Error.mk ~code:Error.e_import2
               ~msg:"wrong file extension on import"
               ~loc
               ~expected:(Some (".tes", "imports must point to a `.tes` unit"))
               ~found:(Some (Filename.basename path, "found this extension"))
               ~hints:[Printf.sprintf "rename the file to `%s` and fix the import"
                         (Filename.remove_extension path ^ ".tes")] ())
        else if not (Sys.file_exists full) then
          Error.raise_
            (Error.mk ~code:Error.e_import1
               ~msg:"import not found"
               ~loc
               ~expected:(Some ("file", Printf.sprintf "`%s` must exist" path))
               ~found:(Some ("missing", "no such file"))
               ~hints:[Printf.sprintf "create `%s` or fix the import path" path] ())
        else if Hashtbl.mem visited (norm_path full) then
          Error.raise_
            (Error.mk ~code:Error.e_import2
               ~msg:"circular import"
               ~loc
               ~hints:[Printf.sprintf "`%s` is already being compiled" path] ())
        else begin
          Hashtbl.replace visited (norm_path full) ();
          (* alias du module importe : `import "./x.tes" as x` rend x::f
             resolvable (is_module_call phase 4, check de visibilite) ;
             without `as`, the alias is the file name without extension *)
          Hashtbl.replace aliases
            (if alias = ""
             then Filename.remove_extension (Filename.basename path)
             else alias)
            path;
          let sub = Parse_driver.parse_file full in
          merge ~file:full ~visited ~kernels ~schedules ~tiles ~pipelines ~fns ~structs ~effects ~traits ~impls ~method_map ~mod_fns ~mod_pub ~aliases ~main_fn ~all_items ~hoisted sub
        end
      | KItem k -> add_kernel k
      | SItem s -> add_schedule s
      | TItem t -> add_tile t
      | PItem p -> Hashtbl.replace pipelines p.pname p
      | StItem st -> Hashtbl.replace structs st.sdname st
      | EItem _ -> ()
      | CItem _ -> ()
      | AItem _ -> ()
      | TrItem t -> Hashtbl.replace traits t.trname t
      | ImItem im ->
        (* hoist impl methods as mangled fns Type__method *)
        List.iter
          (fun m ->
            let mangled = im.imfor ^ "__" ^ m.tmname in
            let params =
              List.map
                (fun (pn, pt) ->
                  match pn, pt with
                  | "self", _ -> ("self", TNamed im.imfor)
                  | _ -> (pn, pt))
                m.tmparams
            in
            let params =
              List.map (fun (n, t) -> (n, t, false, m.tmloc)) params
            in
            let f = { fname = mangled; fparams = params; fret = m.tmret;
                      feffects = [ Pure ]; fbody = (match m.tmbody with Some b -> b | None -> []);
                      fpub = false; fcomptime = false; fgenerics = []; floc = m.tmloc } in
            Hashtbl.replace fns mangled f;
            hoisted := FItem f :: !hoisted;
            Hashtbl.replace method_map (im.imfor, m.tmname) (mangled, m))
          im.immethods;
        let l = Hashtbl.find_opt impls im.imtrait |> Option.value ~default:[] in
        Hashtbl.replace impls im.imtrait (l @ [ im ])
      | MItem m -> hoist_mod ~fns ~structs ~mod_pub ~hoisted m ""
      | EfItem e -> Hashtbl.replace effects e.efname e
      | UItem (path, item, _) ->
        let path_s = String.concat "::" path in
        let full = if path_s = "" then item else path_s ^ "::" ^ item in
        Hashtbl.replace aliases item full
      | FItem f ->
        Hashtbl.replace fns f.fname f;
        if f.fname = "main" then
          (match !main_fn with
           | Some _ ->
             Error.raise_
               (Error.mk ~code:Error.e_parse
                  ~msg:"redefinition of `main`"
                  ~loc:f.floc
                  ~hints:["a single `fn main` is allowed per unit"] ())
           | None -> main_fn := Some f))
    prog.items

(* main pass : returns the resolved environment *)
let run ~file (prog : program) : env =
  let kernels = Hashtbl.create 16 in
  let schedules = Hashtbl.create 16 in
  let tiles = Hashtbl.create 16 in
  let pipelines = Hashtbl.create 16 in
  let fns = Hashtbl.create 16 in
  let structs = Hashtbl.create 8 in
  let effects = Hashtbl.create 8 in
  let traits = Hashtbl.create 8 in
  let impls = Hashtbl.create 8 in
  let method_map = Hashtbl.create 16 in
  let mod_fns = Hashtbl.create 8 in
  let mod_pub = Hashtbl.create 8 in
  let aliases = Hashtbl.create 8 in
  let main_fn = ref None in
  let visited = Hashtbl.create 8 in
  Hashtbl.replace visited (norm_path file) ();
  let all_items = ref [] in
  let hoisted = ref [] in
  merge ~file ~visited ~kernels ~schedules ~tiles ~pipelines ~fns ~structs
    ~effects ~traits ~impls ~method_map ~mod_fns ~mod_pub ~aliases ~main_fn
    ~all_items ~hoisted prog;
  let items =
    List.rev !hoisted
    @ List.filter (function IItem _ | UItem _ -> false | _ -> true) !all_items in
  { kernels; schedules; tiles; pipelines; fns; structs; effects; traits; impls;
    method_map; mod_fns; mod_pub; aliases; main_fn = !main_fn; items }
