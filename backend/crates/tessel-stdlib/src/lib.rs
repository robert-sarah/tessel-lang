//! Tessel std — Phase 2 modules (skeleton).
//!
//! The 9 minimal modules: io, fs, string, vec, option, result, math,
//! time, tensor. The helpers are first emitted as LLVM functions by
//! tessel-codegen (tessel_str_*, tessel_vec_*); this crate centralizes
//! the definitions and will host the shared Rust implementations.

pub mod io {
    //! std::io: println, read_image, write_image.
}

pub mod fs {
    //! std::fs: open, read, write (basic).
}

pub mod string {
    //! std::string: len, split, trim, parse, from, to_uppercase.
}

pub mod vec {
    //! std::vec : push, pop, len, iter.
}

pub mod option {
    //! std::option : is_some, unwrap_or.
}

pub mod result {
    //! std::result : is_ok, unwrap_or.
}

pub mod math {
    //! std::math : sqrt, abs, pow, sin, cos.
}

pub mod time {
    //! std::time : now, Duration.
}

pub mod tensor {
    //! std::tensor : zeros, ones, from_slice.
}
