//! AST definitions and source spans for the `.sona` declarative audio language.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    None,
    Hz,
    KHz,
    Sec,
    Ms,
    Db,
    Lufs,
    Percent,
    Beats,
}

#[derive(Debug, Clone)]
pub struct ParamDef {
    pub name: String,
    pub default_value: f64,
    pub unit: Unit,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub directives: Vec<Directive>,
    pub params: Vec<ParamDef>,
    pub statements: Vec<Stmt>,
}

#[derive(Debug, Clone)]
pub enum Directive {
    Bpm(f64, Span),
    Duration(f64, Unit, Span),
    SampleRate(u32, Span),
    Seed(u64, Span),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        value: Expr,
        span: Span,
    },
    Expr(Expr),
}

#[derive(Debug, Clone)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Number {
        value: f64,
        unit: Unit,
        span: Span,
    },
    String {
        value: String,
        span: Span,
    },
    Bool {
        value: bool,
        span: Span,
    },
    Ident {
        name: String,
        span: Span,
    },
    Call {
        name: String,
        args: Vec<Arg>,
        span: Span,
    },
    Pipe {
        input: Box<Expr>,
        stage_name: String,
        args: Vec<Arg>,
        span: Span,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    UnaryNeg {
        expr: Box<Expr>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Number { span, .. }
            | Expr::String { span, .. }
            | Expr::Bool { span, .. }
            | Expr::Ident { span, .. }
            | Expr::Call { span, .. }
            | Expr::Pipe { span, .. }
            | Expr::Binary { span, .. }
            | Expr::UnaryNeg { span, .. } => *span,
        }
    }
}
