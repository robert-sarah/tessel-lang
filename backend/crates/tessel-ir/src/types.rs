//! Typed internal IR: scalar inference with the same promotion rules as
//! the frontend (adaptive literals, u8/u32 -> i32, bool forbidden in
//! arithmetic). The codegen relies on it to pick LLVM types.

use crate::ast::*;
use crate::TirError;

#[derive(Clone, Debug, PartialEq)]
pub enum ValKind {
    Tensor(TensorTy),
    Scalar(Scalar),
    Index, // index variable (out, sum)
    Nat,   // `where` variable
}

pub struct TyEnv<'m> {
    pub values: std::collections::HashMap<String, ValKind>,
    kernels: &'m Module,
}

impl<'m> TyEnv<'m> {
    pub fn for_kernel(k: &Kernel, module: &'m Module) -> TyEnv<'m> {
        let mut values = std::collections::HashMap::new();
        for (pn, pt) in &k.params {
            match pt {
                ParamTy::Borrow(t) | ParamTy::Owned(t) => {
                    values.insert(pn.clone(), ValKind::Tensor(t.clone()));
                }
            }
        }
        for w in &k.where_vars {
            values.insert(w.clone(), ValKind::Nat);
        }
        TyEnv { values, kernels: module }
    }

    fn class(s: Scalar) -> &'static str {
        match s {
            Scalar::F32 | Scalar::F64 => "float",
            Scalar::I32 | Scalar::U8 | Scalar::U32 | Scalar::Nat => "int",
            Scalar::Usize => "usize",
            Scalar::Bool => "bool",
        }
    }

    /// Scalar type of an expression.
    pub fn ty_of_expr(&mut self, e: &Expr) -> Result<Scalar, TirError> {
        match e {
            Expr::Lit(Lit::Int(_)) => Ok(Scalar::I32),
            Expr::Lit(Lit::Float(_)) => Ok(Scalar::F64),
            Expr::Lit(Lit::Bool(_)) => Ok(Scalar::Bool),
            Expr::Var(v) => match self.values.get(v) {
                Some(ValKind::Scalar(s)) => Ok(*s),
                Some(ValKind::Nat) => Ok(Scalar::Nat),
                Some(ValKind::Index) => Ok(Scalar::I32),
                Some(ValKind::Tensor(_)) => {
                    Err(TirError(format!("`{}` is a tensor and cannot be used as a scalar", v)))
                }
                None => Err(TirError(format!("unknown variable `{}` in .tir", v))),
            },
            Expr::Index(name, idxs) => match self.values.get(name) {
                Some(ValKind::Tensor(t)) => {
                    if idxs.len() > t.dims.len() {
                        return Err(TirError(format!(
                            "too many indices in `{}` (rank {})",
                            name,
                            t.dims.len()
                        )));
                    }
                    Ok(t.elem)
                }
                _ => Err(TirError(format!("`{}` is not an indexable tensor", name))),
            },
            Expr::Bin(op, a, b) => match op {
                BinOp::And | BinOp::Or => {
                    let sa = self.ty_of_expr(a)?;
                    let sb = self.ty_of_expr(b)?;
                    if sa == Scalar::Bool && sb == Scalar::Bool {
                        Ok(Scalar::Bool)
                    } else {
                        Err(TirError(format!("`{}` expects bool && bool", op.sym())))
                    }
                }
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let sa = self.ty_of_expr(a)?;
                    let sb = self.ty_of_expr(b)?;
                    if Self::class(sa) == "bool" || Self::class(sb) == "bool" {
                        Err(TirError(format!("comparison with bool is forbidden (`{}`)", op.sym())))
                    } else {
                        Ok(Scalar::Bool)
                    }
                }
                _ => {
                    let sa = self.ty_of_expr(a)?;
                    let sb = self.ty_of_expr(b)?;
                    self.arith_result(op, sa, sb)
                }
            },
            Expr::Un(UnOp::Not, a) => {
                let s = self.ty_of_expr(a)?;
                if s == Scalar::Bool {
                    Ok(Scalar::Bool)
                } else {
                    Err(TirError("`!` expects bool".into()))
                }
            }
            Expr::Un(UnOp::Neg, a) => self.ty_of_expr(a),
            Expr::Cast(s, a) => {
                let sa = self.ty_of_expr(a)?;
                if sa == Scalar::Bool {
                    Err(TirError("bool cannot be cast with `as`".into()))
                } else {
                    Ok(*s)
                }
            }
            Expr::Panic(_) => Ok(Scalar::Bool), // bottom: accepted everywhere
            Expr::Sum { body, var, lo, hi } => {
                self.expect_int(lo, "sum bound")?;
                self.expect_int(hi, "sum bound")?;
                self.values.insert(var.clone(), ValKind::Index);
                let r = self.ty_of_expr(body);
                self.values.remove(var);
                r
            }
            Expr::Tiles(_, _) => Ok(Scalar::I32),
            Expr::Call(name, args) => {
                let k = self
                    .kernels
                    .kernel(name)
                    .ok_or_else(|| TirError(format!("unknown kernel `{}` in .tir", name)))?;
                if k.params.len() != args.len() {
                    return Err(TirError(format!(
                        "call `{}`: {} args expected, {} found",
                        name,
                        k.params.len(),
                        args.len()
                    )));
                }
                Ok(match &k.ret.elem {
                    s => *s,
                })
            }
        }
    }

    fn arith_result(&self, op: &BinOp, sa: Scalar, sb: Scalar) -> Result<Scalar, TirError> {
        let (ca, cb) = (Self::class(sa), Self::class(sb));
        if ca == "bool" || cb == "bool" {
            return Err(TirError(format!(
                "bool is forbidden in `{}`; use `if` to select",
                op.sym()
            )));
        }
        if ca != cb {
            return Err(TirError(format!(
                "incompatible types in `{}`: {} vs {} (use `as`)",
                op.sym(),
                sa.name(),
                sb.name()
            )));
        }
        Ok(match (ca, sa, sb) {
            ("float", Scalar::F32, _) | ("float", _, Scalar::F32) => Scalar::F32,
            ("float", _, _) => Scalar::F64,
            ("usize", _, _) => Scalar::Usize,
            _ => Scalar::I32,
        })
    }

    fn expect_int(&mut self, e: &Expr, what: &str) -> Result<(), TirError> {
        let s = self.ty_of_expr(e)?;
        match Self::class(s) {
            "int" | "usize" => Ok(()),
            _ => Err(TirError(format!("{} must be an integer", what))),
        }
    }

    /// Checks the body of a kernel (types + ranks). The frontend has already
    /// validated the program; here we defend the codegen against a
    /// hand-crafted .tir.
    pub fn check_kernel(&mut self, k: &Kernel) -> Result<(), TirError> {
        let ret_elem = k.ret.elem;
        self.check_stmts(&k.body, ret_elem)?;
        Ok(())
    }

    fn check_stmts(&mut self, stmts: &[Stmt], ret_elem: Scalar) -> Result<(), TirError> {
        for s in stmts {
            self.check_stmt(s, ret_elem)?;
        }
        Ok(())
    }

    fn check_stmt(&mut self, s: &Stmt, ret_elem: Scalar) -> Result<(), TirError> {
        match s {
            Stmt::Out(idxs, e) => {
                for i in idxs {
                    if let Idx::Var(v) = i {
                        self.values.entry(v.clone()).or_insert(ValKind::Index);
                    }
                }
                let s_ty = self.ty_of_expr(e)?;
                match (Self::class(ret_elem), Self::class(s_ty)) {
                    ("bool", _) | (_, "bool") => {
                        Err(TirError("bool cannot be stored in a tensor".into()))
                    }
                    ("int", "float") => {
                        Err(TirError("float -> int store: use `as`".into()))
                    }
                    _ => Ok(()),
                }
            }
            Stmt::Let(x, e) => {
                let s = self.ty_of_expr(e)?;
                self.values.insert(x.clone(), ValKind::Scalar(s));
                Ok(())
            }
            Stmt::While(_, _) => Ok(()),
            Stmt::If(c, a, b) => {
                let s = self.ty_of_expr(c)?;
                if s != Scalar::Bool {
                    return Err(TirError("`if` condition must be bool".into()));
                }
                self.check_stmts(a, ret_elem)?;
                self.check_stmts(b, ret_elem)
            }
        }
    }
}
