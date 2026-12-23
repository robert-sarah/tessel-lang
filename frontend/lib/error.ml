(* Error codes, diagnostics structure.
   Each error : code + location (file, line, column) + cause
   + conflict (expected/found) + hint. The 10 Phase 1 codes. *)

type t = {
  code : string;
  msg : string;                          (* main cause *)
  file : string;
  line : int;
  col : int;
  end_line : int;
  end_col : int;
  expected : (string * string) option;   (* (value, provenance) *)
  found : (string * string) option;
  hints : string list;
}

exception TesselError of t

let raise_ err = raise (TesselError err)

(* --- the 10 mandatory codes --------------------------------------------- *)
let e_shape   = "E-SHAPE-001"    (* incompatible shapes (matmul, add ...) *)
let e_type    = "E-TYPE-001"     (* incompatible types *)
let e_effect  = "E-EFFECT-001"   (* missing effect (IO in a pure kernel) *)
let e_own_1   = "E-OWN-001"      (* use after move *)
let e_own_2   = "E-OWN-002"      (* double borrow *)
let e_sched   = "E-SCHED-001"    (* invalid schedule *)
let e_file    = "E-FILE-001"     (* extension is not .tes *)
let e_import1 = "E-IMPORT-001"   (* import not found *)
let e_import2 = "E-IMPORT-002"   (* extension on module (forbidden) *)
let e_shape2 = "E-SHAPE-002"
let e_type2 = "E-TYPE-002"
let e_type3 = "E-TYPE-003"
let e_effect2 = "E-EFFECT-002"
let e_own2 = "E-OWN-002"
let e_own3 = "E-OWN-003"
let e_own4 = "E-OWN-004"
let e_sched2 = "E-SCHED-002"
let e_pipe1 = "E-PIPE-001"
let e_pipe2 = "E-PIPE-002"
let e_match = "E-MATCH-001"

let e_parse   = "E-PARSE-001"    (* syntax error *)

(* --- additional codes (40-code audit) ------------------------------------ *)
let e_shape3 = "E-SHAPE-003"     (* broadcasting incompatible between explicit shapes *)
let e_shape4 = "E-SHAPE-004"     (* tensor rank > limit (6D) *)
let e_type4  = "E-TYPE-004"      (* call with a wrong number of arguments *)
let e_type5  = "E-TYPE-005"      (* return incompatible with the signature *)
let e_effect3 = "E-EFFECT-003"   (* handler for an effect not raised in the block *)
let e_effect4 = "E-EFFECT-004"   (* resumption outside a handler *)
let e_own5   = "E-OWN-005"       (* double mutable borrow in the same call *)
let e_sched3 = "E-SCHED-003"     (* tile > problem dimensions *)
let e_pipe3  = "E-PIPE-003"      (* pipeline stage without output type *)
let e_mod1   = "E-MOD-001"       (* module visibility violated *)
let e_mod2   = "E-MOD-002"       (* call cycle between modules *)
let e_thread2 = "E-THREAD-002"   (* join of a non-spawned thread / double join *)
let e_async3 = "E-ASYNC-003"     (* await outside async (kernel/device) *)
let e_attr1  = "E-ATTR-001"      (* unknown attribute *)

let mk ~code ~msg ~loc ?(expected : (string * string) option = None) ?(found : (string * string) option = None) ?(hints = []) () =
  {
    code;
    msg;
    file = loc.Ast.file;
    line = loc.Ast.line;
    col = loc.Ast.col;
    end_line = loc.Ast.end_line;
    end_col = loc.Ast.end_col;
    expected;
    found;
    hints;
  }

let mk_at ~code ~msg ~file ~line ~col ~end_line ~end_col ?(expected : (string * string) option = None) ?(found : (string * string) option = None) ?(hints = []) () =
  {
    code;
    msg;
    file;
    line;
    col;
    end_line;
    end_col;
    expected;
    found;
    hints;
  }

(* error without a precise location (whole-file) *)
let mk_file ~code ~msg ?(hints = []) () =
  {
    code;
    msg;
    file = "";
    line = 1;
    col = 1;
    end_line = 1;
    end_col = 1;
    expected = None;
    found = None;
    hints;
  }
