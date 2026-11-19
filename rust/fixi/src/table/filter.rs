//! Row filters for table binning (spec 5): a small expression language
//! parsed into an AST and evaluated per row. Nothing is ever executed as
//! code, unlike the `new Function` the TypeScript version compiled to.
//!
//! The semantics are those that version had, evaluated on f64 values the
//! way JavaScript does: booleans are 1 / 0, `&&` / `||` return one of their
//! operands, a value is true unless 0 or NaN.
//!
//! ```text
//! expr    := or
//! or      := and ( "||" and )*
//! and     := eq ( "&&" eq )*
//! eq      := rel ( ("==" | "!=" | "=" | "===" | "!==") rel )*
//! rel     := add ( ("<" | "<=" | ">" | ">=") add )*
//! add     := mul ( ("+" | "-") mul )*
//! mul     := unary ( ("*" | "/" | "%") unary )*
//! unary   := ("!" | "-" | "+") unary | primary
//! primary := number | true | false | null | NaN | Infinity | undefined
//!          | "(" expr ")" | column | column "=" [number] ":" [number]
//!          | [Math "."] function "(" [expr ("," expr)*] ")"
//! ```
//!
//! `col=lo:hi` is `(col >= lo && col <= hi)`, `col=lo:` is `col >= lo`,
//! `col=:hi` is `col <= hi`. A single `=` is equality (the TypeScript
//! version rejected it). Functions: abs acos asin atan atan2 ceil cos exp
//! floor log log10 max min pow round sin sqrt tan trunc.

use super::{ColumnRef, Table};
use crate::error::Error;

/// Longest filter accepted, in bytes.
const MAX_LENGTH: usize = 16 * 1024;
/// Deepest nesting (parentheses, unary operators, calls) accepted.
const MAX_DEPTH: usize = 64;
/// Most expression nodes accepted. Evaluation recurses once per node of a
/// left-leaning chain (`x + 1 + 1 + ...`), and WebAssembly's stack is 1 MB.
const MAX_NODES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func {
    Abs,
    Acos,
    Asin,
    Atan,
    Atan2,
    Ceil,
    Cos,
    Exp,
    Floor,
    Log,
    Log10,
    Max,
    Min,
    Pow,
    Round,
    Sin,
    Sqrt,
    Tan,
    Trunc,
}

impl Func {
    fn from_name(name: &str) -> Option<Func> {
        Some(match name {
            "abs" => Func::Abs,
            "acos" => Func::Acos,
            "asin" => Func::Asin,
            "atan" => Func::Atan,
            "atan2" => Func::Atan2,
            "ceil" => Func::Ceil,
            "cos" => Func::Cos,
            "exp" => Func::Exp,
            "floor" => Func::Floor,
            "log" => Func::Log,
            "log10" => Func::Log10,
            "max" => Func::Max,
            "min" => Func::Min,
            "pow" => Func::Pow,
            "round" => Func::Round,
            "sin" => Func::Sin,
            "sqrt" => Func::Sqrt,
            "tan" => Func::Tan,
            "trunc" => Func::Trunc,
            _ => return None,
        })
    }

    /// Exact number of arguments, `None` for any.
    fn arity(self) -> Option<usize> {
        match self {
            Func::Max | Func::Min => None,
            Func::Atan2 | Func::Pow => Some(2),
            _ => Some(1),
        }
    }

    fn apply(self, args: &[f64]) -> f64 {
        let a = args.first().copied().unwrap_or(f64::NAN);
        let b = args.get(1).copied().unwrap_or(f64::NAN);
        match self {
            Func::Abs => a.abs(),
            Func::Acos => a.acos(),
            Func::Asin => a.asin(),
            Func::Atan => a.atan(),
            Func::Atan2 => a.atan2(b),
            Func::Ceil => a.ceil(),
            Func::Cos => a.cos(),
            Func::Exp => a.exp(),
            Func::Floor => a.floor(),
            Func::Log => a.ln(),
            Func::Log10 => a.log10(),
            // JavaScript: any NaN argument gives NaN; no argument, -inf / inf.
            Func::Max => args
                .iter()
                .try_fold(f64::NEG_INFINITY, |m, &v| (!v.is_nan()).then(|| m.max(v)))
                .unwrap_or(f64::NAN),
            Func::Min => args
                .iter()
                .try_fold(f64::INFINITY, |m, &v| (!v.is_nan()).then(|| m.min(v)))
                .unwrap_or(f64::NAN),
            Func::Pow => js_pow(a, b),
            Func::Round => js_round(a),
            Func::Sin => a.sin(),
            Func::Sqrt => a.sqrt(),
            Func::Tan => a.tan(),
            Func::Trunc => a.trunc(),
        }
    }
}

/// `Math.pow`: unlike IEEE `pow`, 1 ** NaN and (+-1) ** (+-inf) are NaN.
fn js_pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        f64::NAN
    } else {
        a.powf(b)
    }
}

/// `Math.round`: halves go up (-2.5 -> -2), unlike `f64::round`.
fn js_round(a: f64) -> f64 {
    if !a.is_finite() {
        return a;
    }
    let floor = a.floor();
    if a - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Num(f64),
    Column(usize),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Plus(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(Func, Vec<Expr>),
}

fn truthy(v: f64) -> bool {
    v != 0.0 && !v.is_nan()
}

fn boolean(b: bool) -> f64 {
    if b {
        1.0
    } else {
        0.0
    }
}

impl Expr {
    fn eval(&self, column: &impl Fn(usize) -> f64) -> f64 {
        match self {
            Expr::Num(v) => *v,
            Expr::Column(c) => column(*c),
            Expr::Not(e) => boolean(!truthy(e.eval(column))),
            Expr::Neg(e) => -e.eval(column),
            Expr::Plus(e) => e.eval(column),
            Expr::Call(f, args) => {
                let values: Vec<f64> = args.iter().map(|a| a.eval(column)).collect();
                f.apply(&values)
            }
            Expr::Binary(op, a, b) => {
                let x = a.eval(column);
                match op {
                    // Short-circuit, returning an operand as JavaScript does.
                    BinOp::And => {
                        if truthy(x) {
                            b.eval(column)
                        } else {
                            x
                        }
                    }
                    BinOp::Or => {
                        if truthy(x) {
                            x
                        } else {
                            b.eval(column)
                        }
                    }
                    _ => {
                        let y = b.eval(column);
                        match op {
                            BinOp::Add => x + y,
                            BinOp::Sub => x - y,
                            BinOp::Mul => x * y,
                            BinOp::Div => x / y,
                            BinOp::Rem => x % y,
                            BinOp::Lt => boolean(x < y),
                            BinOp::Le => boolean(x <= y),
                            BinOp::Gt => boolean(x > y),
                            BinOp::Ge => boolean(x >= y),
                            BinOp::Eq => boolean(x == y),
                            BinOp::Ne => boolean(x != y),
                            BinOp::And | BinOp::Or => unreachable!(),
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Ident(String),
    Op(&'static str),
}

fn invalid(filter: &str, reason: String) -> Error {
    let shown: String = filter.chars().take(80).collect();
    Error::InvalidArgument(format!("invalid filter '{}': {}", shown, reason))
}

fn tokenize(text: &str) -> Result<Vec<Token>, Error> {
    const OPS: [&str; 22] = [
        "===", "!==", "&&", "||", "<=", ">=", "==", "!=", "+", "-", "*", "/", "%", "!", "<", ">",
        "=", "(", ")", ",", ":", ".",
    ];
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Numbers: decimal (with exponent), or 0x hexadecimal.
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            if c == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X')) {
                i += 2;
                let digits = b[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
                if digits == 0 {
                    return Err(invalid(text, format!("bad number at column {}", start + 1)));
                }
                let value = b[i..i + digits].iter().fold(0.0, |acc, &d| {
                    acc * 16.0 + (d as char).to_digit(16).unwrap_or(0) as f64
                });
                i += digits;
                out.push(Token::Num(value));
                continue;
            }
            i += b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            if b.get(i) == Some(&b'.') {
                i += 1;
                i += b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            }
            if matches!(b.get(i), Some(b'e' | b'E')) {
                let mut j = i + 1;
                if matches!(b.get(j), Some(b'+' | b'-')) {
                    j += 1;
                }
                let digits = b[j..].iter().take_while(|c| c.is_ascii_digit()).count();
                if digits > 0 {
                    i = j + digits;
                }
            }
            let literal = &text[start..i];
            let value = literal
                .parse::<f64>()
                .map_err(|_| invalid(text, format!("bad number '{}'", literal)))?;
            out.push(Token::Num(value));
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            i += b[i..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
                .count();
            out.push(Token::Ident(text[start..i].to_string()));
            continue;
        }
        match OPS.iter().find(|op| text[i..].starts_with(*op)) {
            Some(op) => {
                out.push(Token::Op(op));
                i += op.len();
            }
            None => {
                let ch = text[i..].chars().next().unwrap_or('?');
                return Err(invalid(
                    text,
                    format!("unexpected '{}' at column {}", ch, i + 1),
                ));
            }
        }
    }
    Ok(out)
}

struct Parser<'t, 'a> {
    text: &'t str,
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    nodes: usize,
    table: &'t Table<'a>,
}

impl Parser<'_, '_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_at(&self, k: usize) -> Option<&Token> {
        self.tokens.get(self.pos + k)
    }

    fn eat(&mut self, op: &str) -> bool {
        if self.peek() == Some(&Token::Op(op_static(op))) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, op: &str) -> Result<(), Error> {
        if self.eat(op) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{}'", op)))
        }
    }

    fn error(&self, reason: String) -> Error {
        let at = match self.peek() {
            Some(Token::Num(v)) => format!(" near {}", v),
            Some(Token::Ident(s)) => format!(" near '{}'", s),
            Some(Token::Op(op)) => format!(" near '{}'", op),
            None => " at the end".to_string(),
        };
        invalid(self.text, format!("{}{}", reason, at))
    }

    fn node(&mut self) -> Result<(), Error> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(invalid(self.text, format!("more than {} terms", MAX_NODES)));
        }
        Ok(())
    }

    fn deeper(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(invalid(
                self.text,
                format!("nested more than {} levels", MAX_DEPTH),
            ));
        }
        Ok(())
    }

    fn binary(
        &mut self,
        ops: &[(&str, BinOp)],
        next: fn(&mut Self) -> Result<Expr, Error>,
    ) -> Result<Expr, Error> {
        let mut left = next(self)?;
        'outer: loop {
            for (op, bin) in ops {
                if self.eat(op) {
                    self.node()?;
                    let right = next(self)?;
                    left = Expr::Binary(*bin, Box::new(left), Box::new(right));
                    continue 'outer;
                }
            }
            return Ok(left);
        }
    }

    fn or(&mut self) -> Result<Expr, Error> {
        self.binary(&[("||", BinOp::Or)], Self::and)
    }

    fn and(&mut self) -> Result<Expr, Error> {
        self.binary(&[("&&", BinOp::And)], Self::eq)
    }

    fn eq(&mut self) -> Result<Expr, Error> {
        self.binary(
            &[
                ("===", BinOp::Eq),
                ("!==", BinOp::Ne),
                ("==", BinOp::Eq),
                ("!=", BinOp::Ne),
                ("=", BinOp::Eq),
            ],
            Self::rel,
        )
    }

    fn rel(&mut self) -> Result<Expr, Error> {
        self.binary(
            &[
                ("<=", BinOp::Le),
                (">=", BinOp::Ge),
                ("<", BinOp::Lt),
                (">", BinOp::Gt),
            ],
            Self::add,
        )
    }

    fn add(&mut self) -> Result<Expr, Error> {
        self.binary(&[("+", BinOp::Add), ("-", BinOp::Sub)], Self::mul)
    }

    fn mul(&mut self) -> Result<Expr, Error> {
        self.binary(
            &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Rem)],
            Self::unary,
        )
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        for (op, make) in [
            ("!", Expr::Not as fn(Box<Expr>) -> Expr),
            ("-", Expr::Neg),
            ("+", Expr::Plus),
        ] {
            if self.eat(op) {
                self.deeper()?;
                let inner = self.unary()?;
                self.depth -= 1;
                return Ok(make(Box::new(inner)));
            }
        }
        self.primary()
    }

    /// An optional signed number (range bounds).
    fn signed_number(&mut self) -> Option<f64> {
        let negative = matches!(self.peek(), Some(Token::Op("-")))
            && matches!(self.peek_at(1), Some(Token::Num(_)));
        if negative {
            self.pos += 1;
        }
        match self.peek() {
            Some(Token::Num(v)) => {
                let v = *v;
                self.pos += 1;
                Some(if negative { -v } else { v })
            }
            _ => None,
        }
    }

    /// After `column =`: `lo:hi`, `lo:` or `:hi`, if that is what follows.
    fn range(&mut self, column: usize) -> Option<Expr> {
        let save = self.pos;
        let lo = self.signed_number();
        if !self.eat(":") {
            self.pos = save;
            return None;
        }
        let hi = self.signed_number();
        let col = || Box::new(Expr::Column(column));
        let ge = |v: f64| Expr::Binary(BinOp::Ge, col(), Box::new(Expr::Num(v)));
        let le = |v: f64| Expr::Binary(BinOp::Le, col(), Box::new(Expr::Num(v)));
        match (lo, hi) {
            (Some(lo), Some(hi)) => {
                Some(Expr::Binary(BinOp::And, Box::new(ge(lo)), Box::new(le(hi))))
            }
            (Some(lo), None) => Some(ge(lo)),
            (None, Some(hi)) => Some(le(hi)),
            (None, None) => {
                self.pos = save;
                None
            }
        }
    }

    fn call(&mut self, name: &str) -> Result<Expr, Error> {
        let func = Func::from_name(name)
            .ok_or_else(|| invalid(self.text, format!("unknown function '{}'", name)))?;
        self.expect("(")?;
        self.deeper()?;
        let mut args = Vec::new();
        if !self.eat(")") {
            loop {
                args.push(self.or()?);
                if self.eat(")") {
                    break;
                }
                self.expect(",")?;
            }
        }
        self.depth -= 1;
        if let Some(n) = func.arity() {
            if args.len() != n {
                return Err(invalid(
                    self.text,
                    format!(
                        "{}() takes {} argument{}, got {}",
                        name,
                        n,
                        if n == 1 { "" } else { "s" },
                        args.len()
                    ),
                ));
            }
        }
        Ok(Expr::Call(func, args))
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        self.node()?;
        match self.peek().cloned() {
            Some(Token::Num(v)) => {
                self.pos += 1;
                Ok(Expr::Num(v))
            }
            Some(Token::Op("(")) => {
                self.pos += 1;
                self.deeper()?;
                let inner = self.or()?;
                self.depth -= 1;
                self.expect(")")?;
                Ok(inner)
            }
            Some(Token::Ident(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "true" => return Ok(Expr::Num(1.0)),
                    "false" | "null" => return Ok(Expr::Num(0.0)),
                    "NaN" | "undefined" => return Ok(Expr::Num(f64::NAN)),
                    "Infinity" => return Ok(Expr::Num(f64::INFINITY)),
                    "Math" if self.eat(".") => {
                        return match self.peek().cloned() {
                            Some(Token::Ident(f)) => {
                                self.pos += 1;
                                self.call(&f)
                            }
                            _ => Err(self.error("expected a function after 'Math.'".to_string())),
                        };
                    }
                    _ => {}
                }
                if self.peek() == Some(&Token::Op("(")) {
                    return self.call(&name);
                }
                let column = self
                    .table
                    .find(ColumnRef::Name(&name))
                    .map_err(|_| invalid(self.text, format!("unknown column '{}'", name)))?;
                if self.peek() == Some(&Token::Op("=")) {
                    self.pos += 1;
                    if let Some(range) = self.range(column) {
                        return Ok(range);
                    }
                    self.pos -= 1;
                }
                Ok(Expr::Column(column))
            }
            Some(Token::Op(op)) => Err(invalid(self.text, format!("unexpected '{}'", op))),
            None => Err(invalid(self.text, "unexpected end".to_string())),
        }
    }
}

fn op_static(op: &str) -> &'static str {
    [
        "===", "!==", "&&", "||", "<=", ">=", "==", "!=", "+", "-", "*", "/", "%", "!", "<", ">",
        "=", "(", ")", ",", ":", ".",
    ]
    .into_iter()
    .find(|o| *o == op)
    .unwrap_or("")
}

/// A parsed row filter, its column names resolved against a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    expr: Expr,
}

impl Filter {
    /// Parses `text` for rows of `table`. Unknown columns or functions,
    /// syntax errors, overlong or too deeply nested input are
    /// `Error::InvalidArgument`.
    pub fn parse(text: &str, table: &Table) -> Result<Filter, Error> {
        if text.len() > MAX_LENGTH {
            return Err(Error::InvalidArgument(format!(
                "filter is {} bytes long, the limit is {}",
                text.len(),
                MAX_LENGTH
            )));
        }
        let tokens = tokenize(text)?;
        if tokens.is_empty() {
            return Err(invalid(text, "empty".to_string()));
        }
        let mut parser = Parser {
            text,
            tokens,
            pos: 0,
            depth: 0,
            nodes: 0,
            table,
        };
        let expr = parser.or()?;
        if parser.pos != parser.tokens.len() {
            return Err(parser.error("unexpected input".to_string()));
        }
        Ok(Filter { expr })
    }

    /// Whether `row` passes.
    pub fn matches(&self, table: &Table, row: usize) -> bool {
        truthy(self.expr.eval(&|col| table.numeric(row, col)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> f64 {
        let tokens = tokenize(text).expect("tokens");
        let table = test_table();
        let mut p = Parser {
            text,
            tokens,
            pos: 0,
            depth: 0,
            nodes: 0,
            table: &table,
        };
        let e = p.or().expect("parse");
        assert_eq!(p.pos, p.tokens.len(), "{text}: trailing input");
        e.eval(&|c| [10.0, -3.0, f64::NAN][c])
    }

    /// A table with columns X = 10, Y = -3, Z = NaN (values via `eval`).
    fn test_table() -> Table<'static> {
        use crate::header::{Header, Value};
        let names = ["X", "Y", "Z"];
        Table {
            hdu: 1,
            kind: super::super::TableKind::Binary,
            nrows: 1,
            row_width: 0,
            columns: names
                .iter()
                .enumerate()
                .map(|(i, n)| super::super::ColumnInfo {
                    name: n.to_string(),
                    index: i + 1,
                    tform: "1D".into(),
                    code: 'D',
                    element: None,
                    repeat: 1,
                    dims: None,
                    unit: None,
                    tscal: 1.0,
                    tzero: 0.0,
                    tnull: None,
                    tnull_text: None,
                    variable_length: false,
                    offset: 0,
                    width: 8,
                    min: None,
                    max: None,
                })
                .collect(),
            header: {
                let mut h = Header::default();
                h.insert("NAXIS2", Value::Int(1));
                h
            },
            warnings: Vec::new(),
            rows: &[],
            binary: None,
            tzero_2p63: vec![false; 3],
        }
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(eval("1 + 2 * 3"), 7.0);
        assert_eq!(eval("(1 + 2) * 3"), 9.0);
        assert_eq!(eval("10 - 4 - 3"), 3.0);
        assert_eq!(eval("2 * 3 % 4"), 2.0);
        assert_eq!(eval("-x + 1"), -9.0);
        assert_eq!(eval("!0 + 1"), 2.0);
        assert_eq!(eval("1 < 2 == 1"), 1.0);
        assert_eq!(eval("0 || 1 && 0"), 0.0);
        assert_eq!(eval("1 || 0 && 0"), 1.0);
        assert_eq!(eval("x > 5 && y < 0"), 1.0);
        assert_eq!(eval("- -x"), 10.0);
    }

    #[test]
    fn javascript_semantics() {
        assert_eq!(eval("x && y"), -3.0); // returns an operand
        assert_eq!(eval("0 || y"), -3.0);
        assert!(eval("z").is_nan());
        assert_eq!(eval("!z"), 1.0); // NaN is false
        assert_eq!(eval("z == z"), 0.0);
        assert_eq!(eval("true + true"), 2.0);
        assert_eq!(eval("round(-2.5)"), -2.0);
        assert_eq!(eval("round(2.5)"), 3.0);
        assert!(eval("max(1, z)").is_nan());
        assert_eq!(eval("max()"), f64::NEG_INFINITY);
        assert!(eval("pow(1, z)").is_nan());
        assert_eq!(eval("Math.abs(y)"), 3.0);
        assert_eq!(eval("0x10 + 1e1 + .5"), 26.5);
        assert_eq!(eval("x / 0"), f64::INFINITY);
        assert_eq!(eval("-7 % 3"), -1.0);
        assert_eq!(eval("x === 10 && y !== 3"), 1.0);
        assert_eq!(eval("x = 10"), 1.0); // single = is equality
    }

    #[test]
    fn ranges() {
        assert_eq!(eval("x=5:15"), 1.0);
        assert_eq!(eval("x = 11 : 20"), 0.0);
        assert_eq!(eval("y=-5:-1"), 1.0);
        assert_eq!(eval("x=10:"), 1.0);
        assert_eq!(eval("x=:9.5"), 0.0);
        assert_eq!(eval("x=1e1:1e1"), 1.0);
        assert_eq!(eval("x=5:15 && y=:0"), 1.0);
    }

    #[test]
    fn errors_name_the_problem() {
        let table = test_table();
        for (text, needle) in [
            ("unknown > 3", "unknown column 'unknown'"),
            ("frobnicate(x)", "unknown function 'frobnicate'"),
            ("x >", "unexpected end"),
            ("(x", "expected ')'"),
            ("x y", "unexpected input"),
            ("atan2(x)", "takes 2 arguments"),
            ("x $ 2", "unexpected '$'"),
            ("", "empty"),
        ] {
            let err = Filter::parse(text, &table).unwrap_err().to_string();
            assert!(err.contains(needle), "{text:?}: {err}");
        }
    }

    #[test]
    fn hostile_input_is_rejected_not_run() {
        let table = test_table();
        // JSFuck-style: no identifiers, only brackets and operators.
        for text in [
            "[][(![]+[])[+[]]]",
            "(+[![]]+[])",
            "this.constructor",
            "x.constructor('alert(1)')()",
            "`${x}`",
            "x; y",
        ] {
            assert!(Filter::parse(text, &table).is_err(), "{text}");
        }
        // Deep nesting: an error, not a stack overflow.
        let deep = format!("{}x{}", "(".repeat(200), ")".repeat(200));
        assert!(Filter::parse(&deep, &table)
            .unwrap_err()
            .to_string()
            .contains("nested"));
        let deep_unary = format!("{}x", "!".repeat(200));
        assert!(Filter::parse(&deep_unary, &table)
            .unwrap_err()
            .to_string()
            .contains("nested"));
        let deep_calls = format!("{}x{}", "abs(".repeat(200), ")".repeat(200));
        assert!(Filter::parse(&deep_calls, &table)
            .unwrap_err()
            .to_string()
            .contains("nested"));
        // Past the length limit, whatever the nesting.
        let huge = format!("{}x{}", "(".repeat(10_000), ")".repeat(10_000));
        assert!(Filter::parse(&huge, &table).is_err());
        // Very long input.
        let long = format!("x{}", " + 1".repeat(10_000));
        assert!(Filter::parse(&long, &table)
            .unwrap_err()
            .to_string()
            .contains("limit"));
        // Long but legal, and the node limit for long chains.
        let ok = format!("x{}", " + 1".repeat(900));
        assert!(Filter::parse(&ok, &table).is_ok());
        let chain = format!("x{}", "+1".repeat(3_000));
        assert!(Filter::parse(&chain, &table)
            .unwrap_err()
            .to_string()
            .contains("terms"));
    }
}
