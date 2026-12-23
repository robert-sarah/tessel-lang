(* Phase 5 R2 : parsing of performance promises (menhir has already
   extracted the fields) ; unit utilities + condition evaluation.

   REAL detection of cpu.has_avx2 : reading /proc/cpuinfo (flag
   `avx2`), result cached for the lifetime of the process.
   TESSEL_FORCE_NOAVX2=1 forces the answer to false (E-PERF-001 tests). *)

let has_avx2_cache : bool option ref = ref None

(* detects AVX2 on the compilation machine *)
let has_avx2 () : bool =
  match !has_avx2_cache with
  | Some v -> v
  | None ->
    let v =
      match Sys.getenv_opt "TESSEL_FORCE_NOAVX2" with
      | Some v when v <> "" && v <> "0" -> false
      | _ ->
        (try
           let ic = open_in "/proc/cpuinfo" in
           let found = ref false in
           (try
              while true do
                let l = input_line ic in
                (* looks for the word `avx2` in the flags *)
                let n = String.length l in
                let rec go i =
                  if i + 4 <= n then
                    if String.sub l i 4 = "avx2"
                       && (i = 0
                           || (match l.[i - 1] with
                               | ' ' | '\t' | ',' -> true
                               | _ -> false))
                       && (i + 4 = n
                           || (match l.[i + 4] with
                               | ' ' | '\t' | ',' | '\n' -> true
                               | _ -> false))
                    then true
                    else go (i + 1)
                  else false
                in
                if go 0 then found := true
              done
            with End_of_file -> ());
           close_in ic;
           !found
         with _ -> false)
    in
    has_avx2_cache := Some v;
    v

(* conditional : `where cpu.has_avx2` — evaluated on the compilation
   machine (real detection, see has_avx2) *)
let cond_true (cond : string option) : bool =
  match cond with
  | None -> true
  | Some c ->
    let c = String.lowercase_ascii (String.trim c) in
    if (String.length c > 5 && String.sub c 0 5 = "cpu.h")
       || c = "has_avx2" then begin
      let neg = String.length c > 1 && c.[0] = '!' in
      let v = has_avx2 () in
      if neg then not v else v
    end
    else true

let unit_ok (u : string) : bool =
  List.mem u [ "GFLOPS"; "GB/s"; "ms" ]
