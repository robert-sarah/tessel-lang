//! Traversal order of the dimensions: row_major (default) or column_major
//! (the first two dimensions are swapped).

pub use tessel_ir::Order;

/// Permutation of the output dimensions induced by the traversal order.
/// The outermost loop walks `perm[0]`, the innermost `perm[rank-1]`.
/// - RowMajor: identity (i then j);
/// - ColumnMajor: i and j swapped (j then i), other axes unchanged.
pub fn order_perm(order: Order, rank: usize) -> Vec<usize> {
    match order {
        Order::RowMajor => (0..rank).collect(),
        Order::ColumnMajor => {
            let mut p: Vec<usize> = (0..rank).collect();
            if rank >= 2 {
                p.swap(0, 1);
            }
            p
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_major_est_l_identite() {
        assert_eq!(order_perm(Order::RowMajor, 3), vec![0, 1, 2]);
    }

    #[test]
    fn column_major_permute_les_deux_premiers_axes() {
        assert_eq!(order_perm(Order::ColumnMajor, 2), vec![1, 0]);
        assert_eq!(order_perm(Order::ColumnMajor, 3), vec![1, 0, 2]);
        assert_eq!(order_perm(Order::ColumnMajor, 1), vec![0]);
    }
}
