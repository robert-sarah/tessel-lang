# Tutorial 03 — Understanding shapes

Named dimensions (`where M, K, N : Nat`) are unified at compile time: `matmul([3,4],[4,5]) -> [3,5]`. Try `tesselc check examples/invalid/bad_shape.tes`: E-SHAPE-001 with expected/found and a hint. A literal dimension ([1024]) is also supported. Shapes flow through pipelines: an inconsistent stage -> E-PIPE-001.
