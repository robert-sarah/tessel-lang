# Programming Tessel — Chapter 20: Attributes

The original plan called for `#[inline]`, `#[deprecated("...")]`, `#[test]`, `#[bench]`, `#[cfg(...)]` and an E-ATTR-001 diagnostic.

Actual state in 1.0: the lexer **tokenizes** `#[...]` (`%token <string> ATTR` in parser.mly) but no parser production consumes them — attributes are therefore not implemented. Writing `#[inline]` in front of a fn currently yields E-PARSE-001.

Alternatives that actually exist:

- inlining: LLVM -O3 decides (`llc -O3`), no source attribute;
- benchmarks: the `--bench` harness embedded in every scheduled kernel replaces `#[bench]`;
- tests: `tesselc test` runs `e2e_phase4.sh` + `e2e_phase5.sh`;
- deprecation: document it in the README or the package's tpm doc.

The E-ATTR-001 slot and the attributes are reserved for post-1.0 — this chapter stays in the book so that nobody invents them.
