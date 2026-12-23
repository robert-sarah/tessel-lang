//! Explicit vectorization: SIMD width requested for the innermost loop,
//! set via the `llvm.loop.vectorize.*` metadata.

/// Vectorization configuration of a schedule. `width` is the requested
/// vector width (elements per vector); 0 or 1 = no request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorizeCfg {
    pub width: usize,
}

impl VectorizeCfg {
    /// Is vectorization requested? A width of 1 brings nothing
    /// (a single element per vector): treated as disabled.
    pub fn enabled(&self) -> bool {
        self.width > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largeur_0_ou_1_desactivee() {
        assert!(!VectorizeCfg { width: 0 }.enabled());
        assert!(!VectorizeCfg { width: 1 }.enabled());
    }

    #[test]
    fn largeur_superieure_a_1_activee() {
        assert!(VectorizeCfg { width: 4 }.enabled());
        assert!(VectorizeCfg { width: 16 }.enabled());
    }
}
