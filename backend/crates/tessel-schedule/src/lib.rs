//! tessel-schedule: resolution of Tessel Phase 1 schedules.
//!
//! A `.tir` schedule (tile, order, vectorize, parallelize, boundary) is
//! turned into a concrete `AppliedSchedule`, consumed by the codegen:
//! `TilePlan` gives the tile sizes per output dimension, `Order`
//! (row/column major) the traversal order, `VectorizeCfg` the SIMD
//! width, `parallelize` the execution mode (serial or pthreads) and
//! `boundary` the out-of-bounds access policy (clamp / zero_pad).

pub mod order;
pub mod tile;
pub mod vectorize;

pub use order::{order_perm, Order};
pub use tile::TilePlan;
pub use vectorize::VectorizeCfg;

use tessel_ir::{Boundary, Module, Schedule, TileVal, TirError};

/// Schedule resolved and ready for the codegen: every field holds
/// concrete values (the .tir `Ref` tile is resolved or rejected).
#[derive(Clone, Debug)]
pub struct AppliedSchedule {
    /// Tile sizes per output dimension (>= 1).
    pub tile: Vec<i64>,
    /// Traversal order of the dimensions.
    pub order: Order,
    /// Vectorization configuration of the innermost loop.
    pub vectorize: VectorizeCfg,
    /// Parallel execution (pthreads) when true, serial otherwise.
    pub parallelize: bool,
    /// Out-of-bounds access policy for the input tensors.
    pub boundary: Boundary,
}

/// Resolves the module schedule named `name` into an `AppliedSchedule`.
///
/// Errors:
/// - no schedule found for this name (E-SCHED-002);
/// - by-reference tile not resolvable at compile time (E-SCHED-003).
///
/// Defaults taken from the .tir: missing boundary = Clamp (the
/// mathematically safe behavior for stencils), missing vectorize = 1.
pub fn apply(module: &Module, name: &str) -> Result<AppliedSchedule, TirError> {
    let sch: &Schedule = module
        .schedule_for(name)
        .ok_or_else(|| TirError(format!("E-SCHED-002: schedule `{}` not found", name)))?;
    let tile = match &sch.tile {
        TileVal::Lit(v) => v.clone(),
        TileVal::Ref(r) => {
            return Err(TirError(format!(
                "E-SCHED-003: by-reference tile `{}` not resolvable at compile time (Phase 1)",
                r
            )))
        }
    };
    Ok(AppliedSchedule {
        tile,
        order: sch.order,
        vectorize: VectorizeCfg {
            width: sch.vectorize.max(0) as usize,
        },
        parallelize: sch.parallelize,
        boundary: sch.boundary.unwrap_or(Boundary::Clamp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_ir::Order as IrOrder;

    const TIR: &str = r#"(module tessel
  (version "0.2")
  (kernel matmul
    (params
      (A (borrow Tensor f32 [M K]))
      (B (borrow Tensor f32 [K N])))
    (where (M Nat) (K Nat) (N Nat))
    (ret (owned Tensor f32 [M N]))
    (effects)
    (body
      (out [i j]
        (sum (* (A i k) (B k j)) (for k (0 K))))
    )
  )
  (schedule matmul
    (target CPU)
    (tile 16 16)
    (order column_major)
    (vectorize 8)
    (parallelize threads)
    (boundary clamp)
  )
)
"#;

    #[test]
    fn applique_tous_les_champs_du_schedule() {
        let m = tessel_ir::parse_module(TIR).expect("parse");
        let s = apply(&m, "matmul").expect("apply");
        assert_eq!(s.tile, vec![16, 16]);
        assert_eq!(s.order, IrOrder::ColumnMajor);
        assert_eq!(s.vectorize, VectorizeCfg { width: 8 });
        assert!(s.vectorize.enabled());
        assert!(s.parallelize);
        assert_eq!(s.boundary, Boundary::Clamp);
    }

    #[test]
    fn boundary_absent_vaut_clamp_et_vectorize_absent_vaut_1() {
        let src = TIR
            .replace("    (vectorize 8)\n", "")
            .replace("    (boundary clamp)\n", "")
            .replace("(order column_major)\n", "")
            .replace("(parallelize threads)\n", "");
        let m = tessel_ir::parse_module(&src).expect("parse");
        let s = apply(&m, "matmul").expect("apply");
        assert_eq!(s.order, IrOrder::RowMajor);
        assert_eq!(s.vectorize.width, 1);
        assert!(!s.vectorize.enabled());
        assert!(!s.parallelize);
        assert_eq!(s.boundary, Boundary::Clamp);
    }

    #[test]
    fn schedule_unknown_error() {
        let m = tessel_ir::parse_module(TIR).expect("parse");
        let err = apply(&m, "unknown").unwrap_err();
        assert!(err.0.contains("E-SCHED-002"), "message: {}", err.0);
    }

    #[test]
    fn tile_plan_et_order_perm_coherents() {
        let m = tessel_ir::parse_module(TIR).expect("parse");
        let s = apply(&m, "matmul").expect("apply");
        let plan = TilePlan::new(s.tile.clone(), 2).expect("plan");
        assert_eq!(plan.sizes, vec![16, 16]);
        assert_eq!(order_perm(s.order, 2), vec![1, 0]);
    }
}
