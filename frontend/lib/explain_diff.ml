(* Phase 5 R1 : diff between two compilations — compares the perf estimates
   and the schedule fields of the current explanation with the previous one
   (JSON cache written by the driver next to the compiled file). *)

(* flat "key=value" extraction from the JSON : kernel, perf.gflops_est, the
   schedule fields "field: value" — enough for a readable diff *)
let flat (json : string) : (string, string) Hashtbl.t =
  let h = Hashtbl.create 16 in
  String.split_on_char '\n' json
  |> List.iter (fun line ->
      match String.index_opt line ':' with
      | Some i when String.contains line '"' ->
        let k = String.map (fun c -> if c = '"' then ' ' else c) (String.sub line 0 i) |> String.trim in
        let rest = String.sub line (i + 1) (String.length line - i - 1) |> String.trim in
        let rest = if rest <> "" && rest.[0] = '"' then String.sub rest 1 (String.length rest - 1) else rest in
        let stop = try String.index rest '"' with Not_found -> String.length rest in
        let v = String.sub rest 0 stop in
        if k <> "" then Hashtbl.replace h k v
      | _ -> ());
  h

let fmt_float (f : float) : string =
  if f >= 10.0 then Printf.sprintf "%.0f" f
  else if f >= 1.0 then Printf.sprintf "%.1f" f
  else Printf.sprintf "%.2f" f

let diff (old_json : string) (cur : Explain.explain list) : string =
  let old = flat old_json in
  let b = Buffer.create 256 in
  Buffer.add_string b "--diff (vs last compilation)\n";
  List.iter
    (fun (e : Explain.explain) ->
      let oldk = Printf.sprintf "%s" e.Explain.ename in
      (match Hashtbl.find_opt old oldk with
       | _ -> ());
      let gflops_key = "gflops_est" in
      let cur_g = fmt_float e.Explain.eest.Perf_estimator.gflops in
      (match Hashtbl.find_opt old gflops_key with
       | Some oldv when oldv <> cur_g ->
         Buffer.add_string b
           (Printf.sprintf "  ± %s : estimate %s → %s GFLOPS\n" e.Explain.ename oldv cur_g)
       | Some _ ->
         Buffer.add_string b
           (Printf.sprintf "  = %s : estimate %s GFLOPS (unchanged)\n" e.Explain.ename cur_g)
       | None ->
         Buffer.add_string b
           (Printf.sprintf "  + %s : estimate %s GFLOPS (new)\n" e.Explain.ename cur_g));
      List.iter
        (fun (field, value, _) ->
          let k = String.map (fun c -> if c = ' ' || c = ':' then '-' else c) field in
          (match Hashtbl.find_opt old k with
           | Some oldv when oldv <> value ->
             Buffer.add_string b (Printf.sprintf "  ± %s : %s → %s\n" field oldv value)
           | None | Some _ -> ()))
        e.Explain.esched)
    cur;
  Buffer.contents b
