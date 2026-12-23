//! Tessel's typed internal IR (Phase 1).
//! Structures shared by the .tir parser (name), the schedule and the codegen.

/// Scalar types of the language (Phase 1: only these).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    F32,
    F64,
    I32,
    U32,
    U8,
    Bool,
    Nat,
    Usize,
}

impl Scalar {
    pub fn name(&self) -> &'static str {
        match self {
            Scalar::F32 => "f32",
            Scalar::F64 => "f64",
            Scalar::I32 => "i32",
            Scalar::U32 => "u32",
            Scalar::U8 => "u8",
            Scalar::Bool => "bool",
            Scalar::Nat => "Nat",
            Scalar::Usize => "usize",
        }
    }
    pub fn from_name(s: &str) -> Option<Scalar> {
        Some(match s {
            "f32" => Scalar::F32,
            "f64" => Scalar::F64,
            "i32" => Scalar::I32,
            "u32" => Scalar::U32,
            "u8" => Scalar::U8,
            "bool" => Scalar::Bool,
            "Nat" => Scalar::Nat,
            "usize" => Scalar::Usize,
            _ => return None,
        })
    }
}

/// Tensor dimension: a `where` variable or a literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dim {
    Var(String),
    Lit(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TensorTy {
    pub elem: Scalar,
    pub dims: Vec<Dim>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamTy {
    Borrow(TensorTy),
    Owned(TensorTy),
}

impl ParamTy {
    pub fn tensor(&self) -> &TensorTy {
        match self {
            ParamTy::Borrow(t) | ParamTy::Owned(t) => t,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinOp {
    pub fn sym(&self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Not,
    Neg,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Int(i64),
    Float(f64),
    Bool(bool),
}

/// Tensor access index: i, 0, i-1, i+1.
#[derive(Clone, Debug, PartialEq)]
pub enum Idx {
    Var(String),
    Lit(i64),
    Bin(BinOp, Box<Idx>, Box<Idx>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Lit(Lit),
    Var(String),
    Index(String, Vec<Idx>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Un(UnOp, Box<Expr>),
    Sum {
        body: Box<Expr>,
        var: String,
        lo: Box<Expr>,
        hi: Box<Expr>,
    },
    Call(String, Vec<Expr>),
    Cast(Scalar, Box<Expr>),
    Panic(String),
    Tiles(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Out(Vec<Idx>, Expr),
    Let(String, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effects {
    Pure,
    Panic,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    pub name: String,
    pub params: Vec<(String, ParamTy)>,
    pub where_vars: Vec<String>,
    pub ret: TensorTy,
    pub effects: Effects,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    RowMajor,
    ColumnMajor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    Clamp,
    ZeroPad,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TileVal {
    Lit(Vec<i64>),
    Ref(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Schedule {
    pub name: String,
    pub tile: TileVal,
    pub order: Order,
    pub vectorize: i64,
    pub parallelize: bool,
    pub target: String,
    pub boundary: Option<Boundary>,
    /// GPU: shared memory per tile (Phase 3). The frontend does not emit
    /// it in .tir yet; a hand-written .tir may carry it.
    pub shared: bool,
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, TirTy)>,
}

pub struct Module {
    pub kernels: Vec<Kernel>,
    pub schedules: Vec<Schedule>,
    /// imperative fns, Phase 2 (tir v0.2)
    pub fns: Vec<TirFn>,
    /// pipelines, Phase 2 (tir v0.2)
    pub pipelines: Vec<TirPipeline>,
    /// structs, Phase 3 (tir v0.3)
    pub structs: Vec<StructDef>,
    /// GPU target of the schedules (vulkan | cuda | metal), Phase 3
    pub gpu_target: Option<String>,
}

impl Module {
    pub fn kernel(&self, name: &str) -> Option<&Kernel> {
        self.kernels.iter().find(|k| k.name == name)
    }
    pub fn schedule_for(&self, name: &str) -> Option<&Schedule> {
        self.schedules.iter().find(|s| s.name == name)
    }
    /// First kernel that has a schedule (the build target).
    pub fn primary(&self) -> Option<(&Kernel, &Schedule)> {
        // schedule order: first kernel that owns one
        self.schedules.iter().find_map(|s| {
            self.kernel(&s.name).map(|k| (k, s))
        })
    }
}

// ---- v0.2: imperative fns + pipelines -----------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum TirTy {
    F32,
    F64,
    I32,
    U8,
    Bool,
    Str,
    Unit,
    VecOf(Box<TirTy>),
    OptionOf(Box<TirTy>),
    ResultOf(Box<TirTy>, Box<TirTy>),
    Named(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TPat {
    Bind(String),
    Wild,
    None_,
    Some_(Box<TPat>),
    Ok_(Box<TPat>),
    Err_(Box<TPat>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TExpr {
    Str(String),
    Flt(f64),
    Int(i64),
    Bool(bool),          // `true` / `false` literal (i1)
    Var(String),
    Call(String, Vec<TExpr>),
    Method(Box<TExpr>, String, Vec<TExpr>),
    Bin(String, Box<TExpr>, Box<TExpr>),
    Ok_(Box<TExpr>),
    Err_(Box<TExpr>),
    Match(Box<TExpr>, Vec<(TPat, TExpr)>),
    Question(Box<TExpr>),
    StructLit(String, Vec<(String, TExpr)>),
    Field(String, String, Box<TExpr>),   // (struct, field, receiver)
    Not(Box<TExpr>),                     // unary boolean negation `!`
    Cast(String, Box<TExpr>),            // (cast i32 e) / (cast f64 e)
    Unit,
    Ref(Box<TExpr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TirFn {
    pub name: String,
    pub params: Vec<(String, TirTy)>,
    pub ret: Option<TirTy>,
    pub effects: Vec<String>,
    pub body: Vec<TStmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TStmt {
    Let(String, bool, TExpr),
    Assign(String, TExpr),
    Expr(TExpr),
    If(TExpr, Vec<TStmt>, Vec<TStmt>),
    While(TExpr, Vec<TStmt>),
    ForIn(String, TExpr, Vec<TStmt>),
    Return(Option<TExpr>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TirPipeline {
    pub name: String,
    pub input: TirTy,
    pub output: TirTy,
    pub stages: Vec<String>,
}
