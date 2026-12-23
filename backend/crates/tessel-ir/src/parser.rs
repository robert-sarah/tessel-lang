//! .tir parser (versioned S-expressions) — tessel-ir crate.
//! Named dependency (see spec). "Parse valid .tir -> internal IR",
//! "Parse invalid .tir -> clear error".

use crate::ast::*;
use nom::branch::alt;
use nom::{bytes::complete::*, character::complete::*, multi::*, sequence::*, IResult};

/// Parse error with a clear message.
#[derive(Debug, Clone)]
pub struct TirError(pub String);

impl std::fmt::Display for TirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "E-PARSE-001: invalid .tir: {}", self.0)
    }
}

impl std::error::Error for TirError {}

/// Raw S-expression.
#[derive(Debug, Clone, PartialEq)]
pub enum Sexp {
    Atom(String),
    Str(String),
    Num(i64),
    Flt(f64),
    List(Vec<Sexp>),
}

impl Sexp {
    pub fn as_atom(&self) -> Option<&str> {
        match self {
            Sexp::Atom(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Sexp]> {
        match self {
            Sexp::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn head(&self) -> Option<&str> {
        self.as_list()?.first()?.as_atom()
    }
    pub fn expect_list<'a>(&'a self, what: &str) -> Result<&'a [Sexp], TirError> {
        self.as_list()
            .ok_or_else(|| TirError(format!("{}: expected a list, found {:?}", what, self)))
    }
    pub fn expect_atom<'a>(&'a self, what: &str) -> Result<&'a str, TirError> {
        self.as_atom()
            .ok_or_else(|| TirError(format!("{}: expected an atom, found {:?}", what, self)))
    }
    pub fn expect_num(&self, what: &str) -> Result<i64, TirError> {
        match self {
            Sexp::Num(n) => Ok(*n),
            other => Err(TirError(format!("{}: expected an integer, found {:?}", what, other))),
        }
    }
}

fn ws(input: &str) -> IResult<&str, ()> {
    let (input, _) = multispace0(input)?;
    Ok((input, ()))
}

fn atom(input: &str) -> IResult<&str, Sexp> {
    let (input, s) = take_till(|c: char| c.is_whitespace() || "()[],\"".contains(c))(input)?;
    if s.is_empty() {
        return Err(nom::Err::Error(nom::error::Error::new(input, nom::error::ErrorKind::TakeWhile1)));
    }
    if let Ok(n) = s.parse::<i64>() {
        Ok((input, Sexp::Num(n)))
    } else if s.contains('.') && s.parse::<f64>().is_ok() {
        Ok((input, Sexp::Flt(s.parse::<f64>().unwrap())))
    } else {
        Ok((input, Sexp::Atom(s.to_string())))
    }
}
fn quoted(input: &str) -> IResult<&str, Sexp> {
    let (input, _) = char('"')(input)?;
    let (input, s) = take_until("\"")(input)?;
    let (input, _) = char('"')(input)?;
    Ok((input, Sexp::Str(s.to_string())))
}

fn sexp(input: &str) -> IResult<&str, Sexp> {
    alt((
        delimited(ws, quoted, ws),
        delimited(ws, list, ws),
        delimited(ws, atom, ws),
    ))(input)
}

fn list(input: &str) -> IResult<&str, Sexp> {
    // `(...)` same as `[...]`: the frontend emits indices/dims in brackets
    let (input, open) = alt((char('('), char('[')))(input)?;
    let close = if open == '(' { ')' } else { ']' };
    let (input, items) = many0(sexp)(input)?;
    let (input, _) = char(close)(input)?;
    Ok((input, Sexp::List(items)))
}

/// Entry point: .tir text -> root Sexp.
pub fn parse_sexp(src: &str) -> Result<Sexp, TirError> {
    let (rest, s) = sexp(src).map_err(|e| TirError(format!("invalid syntax ({})", e)))?;
    let rest = rest.trim();
    if !rest.is_empty() {
        return Err(TirError(format!("unexpected content after the module: `{}`", rest)));
    }
    Ok(s)
}

// ---- conversion Sexp -> Module -------------------------------------------

fn parse_dims(items: &[Sexp], what: &str) -> Result<Vec<Dim>, TirError> {
    items
        .iter()
        .map(|d| match d {
            Sexp::Atom(v) => Ok(Dim::Var(v.clone())),
            Sexp::Num(n) => Ok(Dim::Lit(*n)),
            other => Err(TirError(format!("{}: invalid dimension {:?}", what, other))),
        })
        .collect()
}

fn parse_tensor(items: &[Sexp], what: &str) -> Result<TensorTy, TirError> {
    // (Tensor ELEM [dims...])
    if items.len() != 3 {
        return Err(TirError(format!("{}: expected `(Tensor elem [dims])`", what)));
    }
    if items[0].expect_atom(what)? != "Tensor" {
        return Err(TirError(format!("{}: expected `Tensor`", what)));
    }
    let elem_name = items[1].expect_atom(what)?;
    let elem = Scalar::from_name(elem_name)
        .ok_or_else(|| TirError(format!("{}: unknown scalar `{}`", what, elem_name)))?;
    // dims: `[M K]` (one list) or flat atoms/numbers
    let flat: Vec<Sexp> = match items.get(2) {
        Some(Sexp::List(l)) if items.len() == 3 => l.clone(),
        _ => items[2..].to_vec(),
    };
    let dims = parse_dims(&flat, what)?;
    Ok(TensorTy { elem, dims })
}

fn parse_param(item: &Sexp) -> Result<(String, ParamTy), TirError> {
    let l = item.expect_list("param")?;
    if l.len() != 2 {
        return Err(TirError("param: expected `(name (owner ...))`".into()));
    }
    let name = l[0].expect_atom("param name")?.to_string();
    let inner = l[1].expect_list("param type")?;
    let (own, body) = match inner.first().and_then(|s| s.as_atom()) {
        Some("borrow") => (true, &inner[1..]),
        Some("owned") => (false, &inner[1..]),
        _ => return Err(TirError(format!("param {}: expected borrow/owned", name))),
    };
    let t = parse_tensor(body, "param type")?;
    Ok((name, if own { ParamTy::Borrow(t) } else { ParamTy::Owned(t) }))
}

fn parse_idx(s: &Sexp) -> Result<Idx, TirError> {
    match s {
        Sexp::Num(n) => Ok(Idx::Lit(*n)),
        Sexp::Atom(a) => Ok(Idx::Var(a.clone())),
        Sexp::List(l) => {
            if l.len() != 3 {
                return Err(TirError("index: expected `(op a b)`".into()));
            }
            let op = match l[0].as_atom() {
                Some("+") => BinOp::Add,
                Some("-") => BinOp::Sub,
                other => return Err(TirError(format!("index: invalid operator {:?}", other))),
            };
            Ok(Idx::Bin(op, Box::new(parse_idx(&l[1])?), Box::new(parse_idx(&l[2])?)))
        }
        other => Err(TirError(format!("invalid index {:?}", other))),
    }
}

const BIN_SYMS: &[(&str, BinOp)] = &[
    ("+", BinOp::Add), ("-", BinOp::Sub), ("*", BinOp::Mul), ("/", BinOp::Div),
    ("%", BinOp::Mod), ("==", BinOp::Eq), ("!=", BinOp::Ne), ("<", BinOp::Lt),
    ("<=", BinOp::Le), (">", BinOp::Gt), (">=", BinOp::Ge), ("&&", BinOp::And), ("||", BinOp::Or),
];

fn parse_expr(s: &Sexp) -> Result<Expr, TirError> {
    match s {
        Sexp::Num(n) => Ok(Expr::Lit(Lit::Int(*n))),
        Sexp::Flt(f) => Ok(Expr::Lit(Lit::Float(*f))),
        Sexp::Atom(a) => match a.as_str() {
            "true" => Ok(Expr::Lit(Lit::Bool(true))),
            "false" => Ok(Expr::Lit(Lit::Bool(false))),
            _ => Ok(Expr::Var(a.clone())),
        },
        Sexp::Str(m) => Ok(Expr::Panic(m.clone())),
        Sexp::List(l) => {
            let head = l.first().and_then(|x| x.as_atom()).unwrap_or("");
            match head {
                "sum" => {
                    if l.len() != 3 {
                        return Err(TirError("sum: expected `(sum e (for v (lo hi)))`".into()));
                    }
                    let for_l = l[2].expect_list("sum for")?;
                    if for_l.len() != 3 || for_l[0].as_atom() != Some("for") {
                        return Err(TirError("sum: expected a `(for v (lo hi))` clause".into()));
                    }
                    let var = for_l[1].expect_atom("sum var")?.to_string();
                    let range = for_l[2].expect_list("sum range")?;
                    if range.len() != 2 {
                        return Err(TirError("sum: expected a `(lo hi)` range".into()));
                    }
                    Ok(Expr::Sum {
                        body: Box::new(parse_expr(&l[1])?),
                        var,
                        lo: Box::new(parse_expr(&range[0])?),
                        hi: Box::new(parse_expr(&range[1])?),
                    })
                }
                "as" => {
                    if l.len() != 3 {
                        return Err(TirError("as: expected `(as type expr)`".into()));
                    }
                    let ty_name = l[1].expect_atom("as type")?;
                    let ty = Scalar::from_name(ty_name)
                        .ok_or_else(|| TirError(format!("as: unknown scalar `{}`", ty_name)))?;
                    Ok(Expr::Cast(ty, Box::new(parse_expr(&l[2])?)))
                }
                "panic" => {
                    let msg = match l.get(1) {
                        Some(Sexp::Str(s)) => s.clone(),
                        _ => return Err(TirError("panic: expected a string message".into())),
                    };
                    Ok(Expr::Panic(msg))
                }
                "tiles" => {
                    if l.len() != 3 {
                        return Err(TirError("tiles: expected `(tiles a b)`".into()));
                    }
                    Ok(Expr::Tiles(Box::new(parse_expr(&l[1])?), Box::new(parse_expr(&l[2])?)))
                }
                "call" => {
                    if l.len() < 2 {
                        return Err(TirError("call: expected a kernel name".into()));
                    }
                    let name = l[1].expect_atom("call name")?.to_string();
                    let mut args = Vec::new();
                    for a in &l[2..] {
                        args.push(parse_expr(a)?);
                    }
                    Ok(Expr::Call(name, args))
                }
                "!" => {
                    if l.len() != 2 {
                        return Err(TirError("!: expected a unary operand".into()));
                    }
                    Ok(Expr::Un(UnOp::Not, Box::new(parse_expr(&l[1])?)))
                }
                "-" if l.len() == 2 => Ok(Expr::Un(UnOp::Neg, Box::new(parse_expr(&l[1])?))),
                _ => {
                    if let Some((_, op)) = BIN_SYMS.iter().find(|(sym, _)| *sym == head) {
                        if l.len() != 3 {
                            return Err(TirError(format!("`{}`: expected a binary expression", head)));
                        }
                        Ok(Expr::Bin(*op, Box::new(parse_expr(&l[1])?), Box::new(parse_expr(&l[2])?)))
                    } else {
                        // tensor access: (img i (- j 1) c)
                        let name = l[0].expect_atom("tensor access")?.to_string();
                        let mut idxs = Vec::new();
                        for i in &l[1..] {
                            idxs.push(parse_idx(i)?);
                        }
                        Ok(Expr::Index(name, idxs))
                    }
                }
            }
        }
        other => Err(TirError(format!("invalid expression {:?}", other))),
    }
}

fn parse_stmt(s: &Sexp) -> Result<Stmt, TirError> {
    let l = s.expect_list("statement")?;
    match l.first().and_then(|x| x.as_atom()) {
        Some("out") => {
            if l.len() != 3 {
                return Err(TirError("out: expected `(out [idx] expr)`".into()));
            }
            let bracket = l[1].expect_list("out indices")?;
            let mut idxs = Vec::new();
            for i in bracket {
                idxs.push(parse_idx(i)?);
            }
            Ok(Stmt::Out(idxs, parse_expr(&l[2])?))
        }
        Some("let") => {
            if l.len() != 3 {
                return Err(TirError("let: expected `(let x expr)`".into()));
            }
            Ok(Stmt::Let(l[1].expect_atom("let name")?.to_string(), parse_expr(&l[2])?))
        }
        Some("if") => {
            if l.len() != 4 {
                return Err(TirError("if: expected `(if cond (then ...) (else ...))`".into()));
            }
            let then_l = l[2].expect_list("if then")?;
            let else_l = l[3].expect_list("if else")?;
            if then_l.first().and_then(|x| x.as_atom()) != Some("then")
                || else_l.first().and_then(|x| x.as_atom()) != Some("else")
            {
                return Err(TirError("if: expected `(then ...)` / `(else ...)` branches".into()));
            }
            let mut then_s = Vec::new();
            for st in &then_l[1..] {
                then_s.push(parse_stmt(st)?);
            }
            let mut else_s = Vec::new();
            for st in &else_l[1..] {
                else_s.push(parse_stmt(st)?);
            }
            Ok(Stmt::If(parse_expr(&l[1])?, then_s, else_s))
        }
        Some("while") => {
            if l.len() < 3 {
                return Err(TirError("while: expected `(while cond (body ...))`".into()));
            }
            let mut body_s = Vec::new();
            for st in &l[2..] {
                body_s.push(parse_stmt(st)?);
            }
            Ok(Stmt::While(parse_expr(&l[1])?, body_s))
        }
        _ => Err(TirError(format!("unknown statement {:?}", l.first()))),
    }
}

fn parse_kernel(l: &[Sexp]) -> Result<Kernel, TirError> {
    if l.len() < 2 {
        return Err(TirError("kernel: name required".into()));
    }
    let name = l[1].expect_atom("kernel name")?.to_string();
    let mut params = Vec::new();
    let mut where_vars = Vec::new();
    let mut ret: Option<TensorTy> = None;
    let mut effects = Effects::Pure;
    let mut body = Vec::new();
    for item in &l[2..] {
        let il = item.expect_list("kernel item")?;
        match il.first().and_then(|x| x.as_atom()) {
            Some("params") => {
                for p in &il[1..] {
                    params.push(parse_param(p)?);
                }
            }
            Some("where") => {
                for w in &il[1..] {
                    let wl = w.expect_list("where var")?;
                    if wl.len() != 2 || wl[1].as_atom() != Some("Nat") {
                        return Err(TirError("where: expected `(V Nat)`".into()));
                    }
                    where_vars.push(wl[0].expect_atom("where name")?.to_string());
                }
            }
            Some("ret") => {
                if il.len() != 2 {
                    return Err(TirError("ret: expected `(ret (owned ...))`".into()));
                }
                let rl = il[1].expect_list("ret type")?;
                match rl.first().and_then(|x| x.as_atom()) {
                    Some("owned") => ret = Some(parse_tensor(&rl[1..], "ret type")?),
                    other => {
                        return Err(TirError(format!(
                            "ret: expected `owned` (Phase 1), found {:?}",
                            other
                        )))
                    }
                }
            }
            Some("effects") => {
                for e in &il[1..] {
                    if e.as_atom() == Some("Panic") {
                        effects = Effects::Panic;
                    } else {
                        return Err(TirError(format!("unknown effect {:?}", e)));
                    }
                }
            }
            Some("body") => {
                for st in &il[1..] {
                    body.push(parse_stmt(st)?);
                }
            }
            other => return Err(TirError(format!("unknown kernel section {:?}", other))),
        }
    }
    let ret = ret.ok_or_else(|| TirError(format!("kernel {}: missing `(ret ...)`", name)))?;
    Ok(Kernel {
        name,
        params,
        where_vars,
        ret,
        effects,
        body,
    })
}

fn parse_schedule(l: &[Sexp]) -> Result<Schedule, TirError> {
    if l.len() < 2 {
        return Err(TirError("schedule: name required".into()));
    }
    let name = l[1].expect_atom("schedule name")?.to_string();
    let mut sch = Schedule {
        name,
        tile: TileVal::Lit(vec![32, 32]),
        order: Order::RowMajor,
        vectorize: 1,
        parallelize: false,
        target: "CPU".into(),
        boundary: None,
        shared: false,
    };
    for item in &l[2..] {
        let il = item.expect_list("schedule field")?;
        match il.first().and_then(|x| x.as_atom()) {
            Some("target") => {
                sch.target = il.get(1).and_then(|x| x.as_atom()).unwrap_or("CPU").to_string();
            }
            Some("tile") => {
                let dims: Result<Vec<i64>, TirError> =
                    il[1..].iter().map(|d| d.expect_num("tile dim")).collect();
                sch.tile = TileVal::Lit(dims?);
            }
            Some("order") => {
                sch.order = match il.get(1).and_then(|x| x.as_atom()) {
                    Some("row_major") => Order::RowMajor,
                    Some("column_major") => Order::ColumnMajor,
                    other => return Err(TirError(format!("invalid order {:?}", other))),
                };
            }
            Some("vectorize") => {
                sch.vectorize = il.get(1).ok_or_else(|| TirError("vectorize: missing value".into()))?.expect_num("vectorize")?;
            }
            Some("parallelize") => {
                sch.parallelize = match il.get(1).and_then(|x| x.as_atom()) {
                    Some("threads") => true,
                    Some("none") => false,
                    other => return Err(TirError(format!("invalid parallelize {:?}", other))),
                };
            }
            Some("boundary") => {
                sch.boundary = Some(match il.get(1).and_then(|x| x.as_atom()) {
                    Some("clamp") => Boundary::Clamp,
                    Some("zero_pad") => Boundary::ZeroPad,
                    other => return Err(TirError(format!("invalid boundary {:?}", other))),
                });
            }
            Some("shared") => {
                // GPU field, Phase 3: (shared true) / (shared false)
                sch.shared = match il.get(1).and_then(|x| x.as_atom()) {
                    Some("true") => true,
                    Some("false") => false,
                    other => return Err(TirError(format!("invalid shared {:?}", other))),
                };
            }
            other => return Err(TirError(format!("unknown schedule field {:?}", other))),
        }
    }
    Ok(sch)
}

/// Sexp racine -> Module.

// ---- tir v0.2: imperative fns + pipelines --------------------------------

fn tir_ty_from_atom(a: &str) -> TirTy {
    match a {
        "u32" | "u64" | "u16" | "usize" | "i64" => TirTy::I32,
        "f32" => TirTy::F32,
        "f64" => TirTy::F64,
        "i32" => TirTy::I32,
        "u8" => TirTy::U8,
        "bool" => TirTy::Bool,
        "String" => TirTy::Str,
        "unit" => TirTy::Unit,
        other => TirTy::Named(other.to_string()),
    }
}

fn parse_tir_ty(s: &Sexp) -> Result<TirTy, TirError> {
    match s {
        Sexp::Atom(a) => Ok(tir_ty_from_atom(a)),
        Sexp::Str(_) => Ok(TirTy::Str),
        Sexp::List(l) if l.is_empty() => Ok(TirTy::Unit),
        Sexp::List(l) => match l.first().and_then(|x| x.as_atom()) {
            // owned/borrow: unwrap (ownership semantics, same ABI)
            Some("owned") | Some("borrow") | Some("mut") => parse_tir_ty(
                l.get(1).ok_or_else(|| TirError("owned/borrow: missing type".into()))?,
            ),
            Some("Vec") => Ok(TirTy::VecOf(Box::new(parse_tir_ty(
                l.get(1).ok_or_else(|| TirError("Vec: missing type".into()))?,
            )?))),
            Some("Option") => Ok(TirTy::OptionOf(Box::new(parse_tir_ty(
                l.get(1).ok_or_else(|| TirError("Option: missing type".into()))?,
            )?))),
            Some("Result") => Ok(TirTy::ResultOf(
                Box::new(parse_tir_ty(
                    l.get(1).ok_or_else(|| TirError("Result: missing type".into()))?,
                )?),
                Box::new(parse_tir_ty(
                    l.get(2).ok_or_else(|| TirError("Result: missing error type".into()))?,
                )?),
            )),
            Some("Tensor") => Ok(TirTy::Named("Tensor".into())),
            Some("tuple") => Ok(TirTy::Named("tuple".into())),
            Some("borrow") | Some("owned") | Some("mut") => parse_tir_ty(
                l.get(1).ok_or_else(|| TirError("ownership without a type".into()))?,
            ),
            other => Err(TirError(format!("unknown v0.2 type {:?}", other))),
        },
        other => Err(TirError(format!("expected a v0.2 type, found {:?}", other))),
    }
}

fn parse_texpr(s: &Sexp) -> Result<TExpr, TirError> {
    match s {
        Sexp::List(l) if l.is_empty() => Ok(TExpr::Unit),
        Sexp::Str(x) => Ok(TExpr::Str(x.clone())),
        Sexp::Num(n) => Ok(TExpr::Int(*n)),
        Sexp::Flt(f) => Ok(TExpr::Flt(*f)),
        Sexp::Atom(a) if a == "true" || a == "false" => Ok(TExpr::Bool(a == "true")),
        Sexp::Atom(a) => Ok(TExpr::Var(a.clone())),
        Sexp::List(l) => {
            let head = l.first().and_then(|x| x.as_atom()).unwrap_or("");
            match head {
                "call" => Ok(TExpr::Call(
                    l.get(1)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("call: expected a name".into()))?
                        .to_string(),
                    l[2..]
                        .iter()
                        .map(parse_texpr)
                        .collect::<Result<Vec<_>, _>>()?,
                )),
                "method" => {
                    // (method recv.name args...): the receiver and the name are
                    // merged into the first atom (e.g. `s.split`);
                    // Phase 3: the receiver may also be an expression
                    // (e.g. (method (call Circle__area shape).to_string))
                    let (recv, name) = match l.get(1).and_then(|x| x.as_atom()) {
                        Some(recv_atom) => {
                            let dot = recv_atom.rfind('.').ok_or_else(|| {
                                TirError("method: receiver without `.name`".into())
                            })?;
                            let recv_name = recv_atom[..dot].to_string();
                            let name = recv_atom[dot + 1..].to_string();
                            // numeric literal as receiver: (method 6765.to_string)
                            if let Ok(v) = recv_name.parse::<i64>() {
                                (TExpr::Int(v), name)
                            } else {
                                (TExpr::Var(recv_name), name)
                            }
                        }
                        None => {
                            // receiver = expression: (method (recv).name args...)
                            let recv_expr = parse_texpr(
                                l.get(1)
                                    .ok_or_else(|| TirError("method: expected a receiver".into()))?,
                            )?;
                            let name_atom = l.get(2).and_then(|x| x.as_atom()).ok_or_else(|| {
                                TirError("method: expected a method name".into())
                            })?;
                            // `.to_string`: the dot sticks to the atom after ')'
                            (recv_expr, name_atom.trim_start_matches('.').to_string())
                        }
                    };
                    let rest_from = if l.get(1).and_then(|x| x.as_atom()).is_some() { 2 } else { 3 };
                    Ok(TExpr::Method(
                        Box::new(recv),
                        name,
                        l.get(rest_from..)
                            .map(|rest| {
                                rest.iter().map(parse_texpr).collect::<Result<Vec<_>, _>>()
                            })
                            .unwrap_or(Ok(vec![]))?,
                    ))
                }
                "+" | "==" | "-" | "*" | "/" | "<" | ">" | "<=" | ">=" | "!=" => {
                    Ok(TExpr::Bin(
                        head.to_string(),
                        Box::new(parse_texpr(
                            l.get(1).ok_or_else(|| TirError("bin: left operand".into()))?,
                        )?),
                        Box::new(parse_texpr(
                            l.get(2).ok_or_else(|| TirError("bin: right operand".into()))?,
                        )?),
                    ))
                }
                "Ok" => Ok(TExpr::Ok_(Box::new(parse_texpr(
                    l.get(1).ok_or_else(|| TirError("Ok: expected a value".into()))?,
                )?))),
                "Err" => Ok(TExpr::Err_(Box::new(parse_texpr(
                    l.get(1).ok_or_else(|| TirError("Err: expected a value".into()))?,
                )?))),
                "match" => {
                    let scrut = parse_texpr(
                        l.get(1).ok_or_else(|| TirError("match: expected a scrutinee".into()))?,
                    )?;
                    let mut arms = Vec::new();
                    for arm in &l[2..] {
                        let al = arm.expect_list("case")?;
                        if al.first().and_then(|x| x.as_atom()) != Some("case") {
                            return Err(TirError("match arm: expected (case ...)`".into()));
                        }
                        // pattern: None | (Ok v) | (Err e) | (Some x) | atom
                        let pat_sexp =
                            al.get(1).ok_or_else(|| TirError("case: expected a pattern".into()))?;
                        let pat = match pat_sexp {
                            Sexp::Atom(a) => match a.as_str() {
                                "None" => TPat::None_,
                                other => TPat::Bind(other.to_string()),
                            },
                            Sexp::List(pl) => {
                                let ph = pl.first().and_then(|x| x.as_atom()).unwrap_or("");
                                let inner = pl
                                    .get(1)
                                    .and_then(|x| x.as_atom())
                                    .unwrap_or("_")
                                    .to_string();
                                match ph {
                                    "Ok" => TPat::Ok_(Box::new(TPat::Bind(inner))),
                                    "Err" => TPat::Err_(Box::new(TPat::Bind(inner))),
                                    "Some" => TPat::Some_(Box::new(TPat::Bind(inner))),
                                    other => {
                                        return Err(TirError(format!(
                                            "unknown pattern `{}`",
                                            other
                                        )))
                                    }
                                }
                            }
                            other => {
                                return Err(TirError(format!("unexpected pattern {:?}", other)))
                            }
                        };
                        let body = parse_texpr(
                            al.get(2).ok_or_else(|| TirError("case: expected a body".into()))?,
                        )?;
                        arms.push((pat, body));
                    }
                    Ok(TExpr::Match(Box::new(scrut), arms))
                }
                "structlit" => {
                    let name = l
                        .get(1)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("structlit: expected a name".into()))?
                        .to_string();
                    let mut fields = Vec::new();
                    for item in &l[2..] {
                        if let Some(fl) = item.expect_list("field").ok() {
                            if let (Some(f), Some(v)) =
                                (fl.first().and_then(|x| x.as_atom()), fl.get(1))
                            {
                                fields.push((f.to_string(), parse_texpr(v)?));
                            }
                        }
                    }
                    Ok(TExpr::StructLit(name, fields))
                }
                "&" => {
                    let inner = parse_texpr(
                        l.get(1).ok_or_else(|| TirError("&: expected an operand".into()))?,
                    )?;
                    Ok(TExpr::Ref(Box::new(inner)))
                }
                "!" => {
                    let inner = parse_texpr(
                        l.get(1).ok_or_else(|| TirError("!: expected an operand".into()))?,
                    )?;
                    Ok(TExpr::Not(Box::new(inner)))
                }
                "as" | "cast" => {
                    // (as i32 e) / (cast i32 e): numeric conversion
                    let ty = l
                        .get(1)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("cast: expected a type".into()))?
                        .to_string();
                    let inner = parse_texpr(
                        l.get(2).ok_or_else(|| TirError("cast: expected an expression".into()))?,
                    )?;
                    Ok(TExpr::Cast(ty, Box::new(inner)))
                }
                "panic" => {
                    // (panic msg) -> panic call (Phase 4: E-PANIC at runtime)
                    let inner = parse_texpr(
                        l.get(1).ok_or_else(|| TirError("panic: expected a message".into()))?,
                    )?;
                    Ok(TExpr::Call("panic".into(), vec![inner]))
                }
                "?" => {
                    // `?` operator: Result propagation (Phase 4, threads)
                    let inner = parse_texpr(
                        l.get(1).ok_or_else(|| TirError("?: expected an expression".into()))?,
                    )?;
                    Ok(TExpr::Question(Box::new(inner)))
                }
                "var" => {
                    let n = l
                        .get(1)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("var: expected a name".into()))?
                        .to_string();
                    Ok(TExpr::Var(n))
                }
                "getfield" => {
                    let tname = l
                        .get(1)
                        .and_then(|x| x.as_atom())
                        .unwrap_or("")
                        .to_string();
                    let fname = l
                        .get(2)
                        .and_then(|x| x.as_atom())
                        .unwrap_or("")
                        .to_string();
                    let recv = parse_texpr(
                        l.get(3).ok_or_else(|| TirError("getfield: receiver".into()))?,
                    )?;
                    Ok(TExpr::Field(tname, fname, Box::new(recv)))
                }
                other => Err(TirError(format!("unknown v0.2 expression `{}`", other))),
            }
        }
    }
}

fn parse_tstmt(s: &Sexp) -> Result<TStmt, TirError> {
    let l = s.expect_list("stmt v0.2")?;
    match l.first().and_then(|x| x.as_atom()) {
        Some("expr") => Ok(TStmt::Expr(parse_texpr(
            l.get(1).ok_or_else(|| TirError("expr: expected an expression".into()))?,
        )?)),
        Some("for") => {
            // (for var collection (expr ...)...)
            let var = l
                .get(1)
                .and_then(|x| x.as_atom())
                .ok_or_else(|| TirError("for: expected a variable".into()))?
                .to_string();
            let col = parse_texpr(
                l.get(2).ok_or_else(|| TirError("for: expected a collection".into()))?,
            )?;
            let mut body = Vec::new();
            for st in &l[3..] {
                body.push(parse_tstmt(st)?);
            }
            Ok(TStmt::ForIn(var, col, body))
        }
        Some("return") => {
            let v = match l.get(1) {
                Some(e) => Some(parse_texpr(e)?),
                None => None,
            };
            Ok(TStmt::Return(v))
        }
        Some("if") => {
            let cond = parse_texpr(
                l.get(1).ok_or_else(|| TirError("if: expected a condition".into()))?,
            )?;
            let mut then_stmts = Vec::new();
            let mut else_stmts = Vec::new();
            for item in &l[2..] {
                let il = item.expect_list("if item")?;
                match il.first().and_then(|x| x.as_atom()) {
                    Some("then") => {
                        for st in &il[1..] {
                            then_stmts.push(parse_tstmt(st)?);
                        }
                    }
                    Some("else") => {
                        for st in &il[1..] {
                            else_stmts.push(parse_tstmt(st)?);
                        }
                    }
                    other => {
                        return Err(TirError(format!("unknown if item {:?}", other)))
                    }
                }
            }
            Ok(TStmt::If(cond, then_stmts, else_stmts))
        }
        Some("while") => {
            // (while cond stmt...)
            let cond = parse_texpr(
                l.get(1).ok_or_else(|| TirError("while: expected a condition".into()))?,
            )?;
            let mut body = Vec::new();
            for st in &l[2..] {
                body.push(parse_tstmt(st)?);
            }
            Ok(TStmt::While(cond, body))
        }
        Some("assign") => {
            // (assign x e): mutation of a variable declared `let mut`
            let name = l
                .get(1)
                .and_then(|x| x.as_atom())
                .ok_or_else(|| TirError("assign: expected a variable".into()))?
                .to_string();
            let v = parse_texpr(
                l.get(2).ok_or_else(|| TirError("assign: expected a value".into()))?,
            )?;
            Ok(TStmt::Assign(name, v))
        }
        Some("let") => {
            // (let x e) | (let mut x e)
            if l.get(1).and_then(|x| x.as_atom()) == Some("mut") {
                Ok(TStmt::Let(
                    l.get(2)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("let mut: expected a name".into()))?
                        .to_string(),
                    true,
                    parse_texpr(
                        l.get(3).ok_or_else(|| TirError("let mut: expected a value".into()))?,
                    )?,
                ))
            } else {
                Ok(TStmt::Let(
                    l.get(1)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("let: expected a name".into()))?
                        .to_string(),
                    false,
                    parse_texpr(
                        l.get(2).ok_or_else(|| TirError("let: expected a value".into()))?,
                    )?,
                ))
            }
        }
        other => Err(TirError(format!("unknown v0.2 statement {:?}", other))),
    }
}

fn parse_tir_fn(l: &[Sexp]) -> Result<TirFn, TirError> {
    let name = l
        .get(1)
        .and_then(|x| x.as_atom())
        .ok_or_else(|| TirError("fn: expected a name".into()))?
        .to_string();
    let mut params = Vec::new();
    let mut ret = None;
    let mut effects = Vec::new();
    let mut body = Vec::new();
    for item in &l[2..] {
        let il = item.expect_list("fn item")?;
        match il.first().and_then(|x| x.as_atom()) {
            Some("params") => {
                for p in &il[1..] {
                    let pl = p.expect_list("param")?;
                    let pname = pl
                        .get(0)
                        .and_then(|x| x.as_atom())
                        .ok_or_else(|| TirError("param: expected a name".into()))?
                        .to_string();
                    let pty = match pl.get(1) {
                        Some(Sexp::List(_)) => parse_tir_ty(pl.get(1).unwrap())?,
                        Some(Sexp::Atom(a)) if a.as_str() == "mut" => parse_tir_ty(
                            pl.get(2).ok_or_else(|| TirError("mut without a type".into()))?,
                        )?,
                        Some(Sexp::Atom(a)) if a.as_str() == "borrow" || a.as_str() == "owned" => {
                            parse_tir_ty(
                                pl.get(2).ok_or_else(|| TirError("owner without a type".into()))?,
                            )?
                        }
                        Some(a) => tir_ty_from_atom(
                            a.as_atom().ok_or_else(|| TirError("param: expected a type".into()))?,
                        ),
                        None => return Err(TirError("param: expected a type".into())),
                    };
                    params.push((pname, pty));
                }
            }
            Some("ret") => {
                ret = match il.get(1) {
                    Some(Sexp::Atom(a)) if a.as_str() == "unit" => None,
                    Some(t) => Some(parse_tir_ty(t)?),
                    None => None,
                };
            }
            Some("effects") => {
                effects = il[1..]
                    .iter()
                    .filter_map(|x| x.as_atom().map(|a| a.to_string()))
                    .collect();
            }
            Some("body") => {
                for st in &il[1..] {
                    body.push(parse_tstmt(st)?);
                }
            }
            other => return Err(TirError(format!("unknown fn item {:?}", other))),
        }
    }
    Ok(TirFn { name, params, ret, effects, body })
}

fn parse_tir_pipeline(l: &[Sexp]) -> Result<TirPipeline, TirError> {
    let name = l
        .get(1)
        .and_then(|x| x.as_atom())
        .ok_or_else(|| TirError("pipeline: expected a name".into()))?
        .to_string();
    let mut input = TirTy::Named("Tensor".into());
    let mut output = TirTy::Named("Tensor".into());
    let mut stages = Vec::new();
    for item in &l[2..] {
        let il = item.expect_list("pipeline item")?;
        match il.first().and_then(|x| x.as_atom()) {
            Some("in") => {
                input = parse_tir_ty(
                    il.get(1).ok_or_else(|| TirError("in: expected a type".into()))?,
                )?
            }
            Some("out") => {
                output = parse_tir_ty(
                    il.get(1).ok_or_else(|| TirError("out: expected a type".into()))?,
                )?
            }
            Some("stages") => {
                stages = il[1..]
                    .iter()
                    .filter_map(|x| x.as_atom().map(|a| a.to_string()))
                    .collect();
            }
            Some("where") => {}
            other => return Err(TirError(format!("unknown pipeline item {:?}", other))),
        }
    }
    Ok(TirPipeline { name, input, output, stages })
}

pub fn module_from_sexp(root: &Sexp) -> Result<Module, TirError> {
    let l = root.expect_list("module")?;
    if l.first().and_then(|x| x.as_atom()) != Some("module")
        || l.get(1).and_then(|x| x.as_atom()) != Some("tessel")
    {
        return Err(TirError("expected `(module tessel ...)` at the top".into()));
    }
    // version required at the top
    match l.get(2) {
        Some(v) => {
            let vl = v.expect_list("version")?;
            if vl.first().and_then(|x| x.as_atom()) != Some("version") {
                return Err(TirError("the version must come right after (module tessel".into()));
            }
            let ver = match vl.get(1) {
                Some(Sexp::Str(s)) => s.clone(),
                Some(v) => v.as_atom().unwrap_or("").to_string(),
                None => String::new(),
            };
            if ver != "0.1" && ver != "0.2" && ver != "0.3" {
                return Err(TirError(format!("unsupported .tir version: `{}` (expected \"0.1\")", ver)));
            }
        }
        None => return Err(TirError("`(version \"0.1\")` required at the top".into())),
    }
    let mut module = Module { kernels: vec![], schedules: vec![], fns: vec![], pipelines: vec![], structs: vec![], gpu_target: None };
    for item in &l[3..] {
        let il = item.expect_list("module item")?;
        match il.first().and_then(|x| x.as_atom()) {
            Some("kernel") => module.kernels.push(parse_kernel(il)?),
            Some("schedule") => {
                let sch = parse_schedule(il)?;
                if sch.target == "GPU" {
                    module.gpu_target = Some(
                        il.iter()
                            .filter_map(|x| x.as_atom())
                            .find(|a| *a == "vulkan" || *a == "cuda" || *a == "metal")
                            .map(|a| a.to_string())
                            .unwrap_or_else(|| "vulkan".into()),
                    );
                }
                module.schedules.push(sch);
            }
            Some("fn") => module.fns.push(parse_tir_fn(il)?),
            Some("pipeline") => module.pipelines.push(parse_tir_pipeline(il)?),
            Some("struct") => {
                let name = il.get(1).and_then(|x| x.as_atom()).unwrap_or("").to_string();
                let mut fields = Vec::new();
                for item in &il[2..] {
                    if let Some(fl) = item.expect_list("field").ok() {
                        if fl.first().and_then(|x| x.as_atom()) == Some("field") {
                            let fname = fl.get(1).and_then(|x| x.as_atom()).unwrap_or("").to_string();
                            let fty = match fl.get(2) {
                                Some(t) => parse_tir_ty(t).unwrap_or(TirTy::F64),
                                None => TirTy::F64,
                            };
                            fields.push((fname, fty));
                        }
                    }
                }
                module.structs.push(StructDef { name, fields });
            }
            Some("schedvalue") | Some("tile_decl") | Some("enum") | Some("const")
            | Some("type") => {}
            other => {
                return Err(TirError(format!("unknown module item {:?}", other)));
            }
        }
    }
    Ok(module)
}

/// Full parse: text -> Module.
pub fn parse_module(src: &str) -> Result<Module, TirError> {
    let root = parse_sexp(src)?;
    module_from_sexp(&root)
}

// ---- round-trip -----------------------------------------------------------

/// Canonical re-emission of a Sexp (for the .tir -> AST -> .tir round-trip).
pub fn write_canonical(s: &Sexp) -> String {
    fn go(s: &Sexp, out: &mut String) {
        match s {
            Sexp::Atom(a) => {
                out.push_str(a);
                out.push(' ');
            }
            Sexp::Str(m) => {
                out.push('"');
                out.push_str(m);
                out.push_str("\" ");
            }
            Sexp::Num(n) => {
                out.push_str(&n.to_string());
                out.push(' ');
            }
            Sexp::Flt(f) => {
                let s = format!("{}", f);
                out.push_str(&s);
                if !s.contains('.') && !s.contains('e') {
                    out.push_str(".0");
                }
                out.push(' ');
            }
            Sexp::List(l) => {
                out.push('(');
                for item in l {
                    go(item, out);
                }
                if out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(") ");
            }
        }
    }
    let mut out = String::new();
    go(s, &mut out);
    out.trim_end().to_string()
}
