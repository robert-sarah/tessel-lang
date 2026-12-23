(* Phase 5 R3 : algebraic composition of schedules.
   compose(s1, s2) : the fields of s2 overwrite those of s1, the others
   are kept ; fallback(s1, s2) : try 1, then 2. *)

open Schedule_value

let compose (a : srec) (b : srec) : srec = combine ~base:a b

let fallback (a : srec) (b : srec) : srec = { a with sfallback = Some b }
