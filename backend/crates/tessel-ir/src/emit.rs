//! Canonical .tir emission (round-trip: parse -> emit -> stable parse).

use crate::ast::*;
use std::fmt::Write;

/// Canonical .tir text of a module.
pub fn emit_canonical(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "(module tessel");
    let _ = writeln!(out, "  (version \"0.1\")");
    for k in &module.kernels {
        let _ = writeln!(out, "  (kernel {}", k.name);
        let _ = writeln!(out, "    (params");
        for (pn, pt) in &k.params {
            let own = match pt {
                ParamTy::Borrow(_) => "borrow",
                ParamTy::Owned(_) => "owned",
            };
            let t = pt.tensor();
            let dims: Vec<String> = t
                .dims
                .iter()
                .map(|d| match d {
                    Dim::Var(v) => v.clone(),
                    Dim::Lit(n) => n.to_string(),
                })
                .collect();
            let _ = writeln!(
                out,
                "      ({} ({} Tensor {} [{}]))",
                pn,
                own,
                t.elem.name(),
                dims.join(" ")
            );
        }
        let _ = writeln!(out, "    )");
        let wheres: Vec<String> = k
            .where_vars
            .iter()
            .map(|w| format!("({} Nat)", w))
            .collect();
        let _ = writeln!(out, "    (where {})", wheres.join(" "));
        let rdims: Vec<String> = k
            .ret
            .dims
            .iter()
            .map(|d| match d {
                Dim::Var(v) => v.clone(),
                Dim::Lit(n) => n.to_string(),
            })
            .collect();
        let _ = writeln!(
            out,
            "    (ret (owned Tensor {} [{}]))",
            k.ret.elem.name(),
            rdims.join(" ")
        );
        match k.effects {
            Effects::Pure => {
                let _ = writeln!(out, "    (effects)");
            }
            Effects::Panic => {
                let _ = writeln!(out, "    (effects (Panic))");
            }
        }
        let _ = writeln!(out, "    (body");
        for s in &k.body {
            write_stmt(&mut out, s, 6);
        }
        let _ = writeln!(out, "    )");
        let _ = writeln!(out, "  )");
    }
    for s in &module.schedules {
        let _ = writeln!(out, "  (schedule {}", s.name);
        let _ = writeln!(out, "    (target {})", s.target);
        if let TileVal::Lit(dims) = &s.tile {
            let ds: Vec<String> = dims.iter().map(|d| d.to_string()).collect();
            let _ = writeln!(out, "    (tile {})", ds.join(" "));
        }
        let _ = writeln!(
            out,
            "    (order {})",
            match s.order {
                Order::RowMajor => "row_major",
                Order::ColumnMajor => "column_major",
            }
        );
        let _ = writeln!(out, "    (vectorize {})", s.vectorize);
        let _ = writeln!(
            out,
            "    (parallelize {})",
            if s.parallelize { "threads" } else { "none" }
        );
        if s.shared {
            let _ = writeln!(out, "    (shared true)");
        }
        if let Some(b) = s.boundary {
            let _ = writeln!(
                out,
                "    (boundary {})",
                match b {
                    Boundary::Clamp => "clamp",
                    Boundary::ZeroPad => "zero_pad",
                }
            );
        }
        let _ = writeln!(out, "  )");
    }
    let _ = writeln!(out, ")");
    out
}

fn write_idx(out: &mut String, i: &Idx) {
    match i {
        Idx::Var(v) => out.push_str(v),
        Idx::Lit(n) => out.push_str(&n.to_string()),
        Idx::Bin(op, a, b) => {
            let _ = write!(out, "({} ", op.sym());
            write_idx(out, a);
            out.push(' ');
            write_idx(out, b);
            out.push(')');
        }
    }
}

fn write_expr(out: &mut String, e: &Expr) {
    match e {
        Expr::Lit(Lit::Int(n)) => out.push_str(&n.to_string()),
        Expr::Lit(Lit::Float(f)) => {
            let s = format!("{}", f);
            out.push_str(&s);
            if !s.contains('.') && !s.contains('e') {
                out.push_str(".0");
            }
        }
        Expr::Lit(Lit::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        Expr::Var(v) => out.push_str(v),
        Expr::Index(name, idxs) => {
            let _ = write!(out, "({} ", name);
            for (i, ix) in idxs.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_idx(out, ix);
            }
            out.push(')');
        }
        Expr::Bin(op, a, b) => {
            let _ = write!(out, "({} ", op.sym());
            write_expr(out, a);
            out.push(' ');
            write_expr(out, b);
            out.push(')');
        }
        Expr::Un(UnOp::Not, a) => {
            let _ = write!(out, "(! ");
            write_expr(out, a);
            out.push(')');
        }
        Expr::Un(UnOp::Neg, a) => {
            let _ = write!(out, "(- ");
            write_expr(out, a);
            out.push(')');
        }
        Expr::Sum { body, var, lo, hi } => {
            let _ = write!(out, "(sum ");
            write_expr(out, body);
            let _ = write!(out, " (for {} (", var);
            write_expr(out, lo);
            out.push(' ');
            write_expr(out, hi);
            out.push_str(")))");
        }
        Expr::Call(name, args) => {
            let _ = write!(out, "(call {}", name);
            for a in args {
                out.push(' ');
                write_expr(out, a);
            }
            out.push(')');
        }
        Expr::Cast(s, a) => {
            let _ = write!(out, "(as {} ", s.name());
            write_expr(out, a);
            out.push(')');
        }
        Expr::Panic(m) => {
            let _ = write!(out, "(panic \"{}\")", m);
        }
        Expr::Tiles(a, b) => {
            let _ = write!(out, "(tiles ");
            write_expr(out, a);
            out.push(' ');
            write_expr(out, b);
            out.push(')');
        }
    }
}

fn write_stmt(out: &mut String, s: &Stmt, indent: usize) {
    let pad = " ".repeat(indent);
    match s {
        Stmt::Out(idxs, e) => {
            let _ = write!(out, "{}(out [", pad);
            for (i, ix) in idxs.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_idx(out, ix);
            }
            out.push_str("]\n");
            let _ = write!(out, "{}  ", pad);
            write_expr(out, e);
            out.push_str(")\n");
        }
        Stmt::Let(x, e) => {
            let _ = write!(out, "{}(let {} ", pad, x);
            write_expr(out, e);
            out.push_str(")\n");
        }
        Stmt::While(cond, body) => {
            let _ = write!(out, "{}(while ", pad);
            write_expr(out, cond);
            out.push('\n');
            for st in body {
                write_stmt(out, st, indent + 2);
            }
            let _ = write!(out, "{})\n", pad);
        }
        Stmt::If(c, a, b) => {
            let _ = write!(out, "{}(if ", pad);
            write_expr(out, c);
            out.push_str(" (then\n");
            for st in a {
                write_stmt(out, st, indent + 4);
            }
            out.push_str(&format!("{})  (else\n", pad));
            for st in b {
                write_stmt(out, st, indent + 4);
            }
            out.push_str(&format!("{})  )\n", pad));
        }
    }
}
