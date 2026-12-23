//! Resolved tiling plan: concrete sizes per output dimension.
//!
//! The source schedule may carry a `tile` shorter than the output rank
//! (e.g. `(tile 4 4)` on a rank-3 output): missing dimensions are
//! padded with 1 (no tiling on those axes).

use tessel_ir::TirError;

/// Resolved tile sizes, one entry per output dimension.
/// `sizes[d]` = tile width along dimension `d`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TilePlan {
    pub sizes: Vec<i64>,
}

impl TilePlan {
    /// Resolves a source `tile` for an output of rank `rank`:
    /// - the tile must not be empty nor exceed the output rank;
    /// - sizes must be >= 1;
    /// - missing dimensions are padded with 1.
    pub fn new(tile: Vec<i64>, rank: usize) -> Result<TilePlan, TirError> {
        if tile.is_empty() {
            return Err(TirError(
                "E-SCHED-004: empty tile (at least one size required)".into(),
            ));
        }
        if tile.len() > rank {
            return Err(TirError(format!(
                "E-SCHED-005: tile depth {} > output rank {}",
                tile.len(),
                rank
            )));
        }
        if tile.iter().any(|&s| s < 1) {
            return Err(TirError(format!(
                "E-SCHED-006: invalid tile sizes {:?} (>= 1 required)",
                tile
            )));
        }
        let mut sizes = tile;
        sizes.resize(rank, 1);
        Ok(TilePlan { sizes })
    }

    /// Rank covered by the plan (== output rank after padding).
    pub fn rank(&self) -> usize {
        self.sizes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_completes_les_dimensions_manquantes() {
        let p = TilePlan::new(vec![4, 4], 3).expect("plan 2D -> rank 3");
        assert_eq!(p.sizes, vec![4, 4, 1]);
        assert_eq!(p.rank(), 3);
    }

    #[test]
    fn tile_plus_profond_que_le_rang_refuse() {
        assert!(TilePlan::new(vec![4, 4, 4], 2).is_err());
    }

    #[test]
    fn tile_vide_refuse() {
        assert!(TilePlan::new(vec![], 2).is_err());
    }

    #[test]
    fn tile_taille_nulle_refuse() {
        assert!(TilePlan::new(vec![0, 4], 2).is_err());
    }
}
