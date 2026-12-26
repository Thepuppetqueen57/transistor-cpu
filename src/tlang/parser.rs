//! Turns tokens into a syntax tree. Every node knows its line number, so
//! errors can say where they are.

use super::lexer::{lex, Tok, Token};

/// One source file: its `.bits` and `.ram` lines, and what it declares.
#[derive(Debug)]
pub struct File {
    pub name: String,
    pub directives: Vec<Directive>,
    pub items: Vec<Item>,
}

/// A line such as `.bits 8` or `.ram 16K`.
#[derive(Debug)]
pub struct Directive {
    pub name: String,
    pub arg: String,
    pub line: usize,
}

#[derive(Debug)]
pub struct Item {
    pub line: usize,
    pub kind: ItemKind,
}

#[derive(Debug)]
pub enum ItemKind {
    /// `import "file.t";`
    Import(String),
    /// `const NAME = value;`
    Const(String, Expr),
    /// `let NAME;`, `let NAME = value;` or `let NAME[size];`
    Global { name: String, size: Option<Expr>, init: Option<Expr> },
    Function(Function),
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
}

#[derive(Debug)]
pub struct Stmt {
    pub line: usize,
    pub kind: StmtKind,
}

#[derive(Debug)]
pub enum StmtKind {
    Let(String, Option<Expr>),
    /// `target = value;`, or `target op= value;` when `op` is set
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    Expr(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    For { init: Option<Box<Stmt>>, cond: Option<Expr>, step: Option<Box<Stmt>>, body: Vec<Stmt> },
    Break,
    Continue,
    Return(Option<Expr>),
    Block(Vec<Stmt>),
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub line: usize,
    pub kind: ExprKind,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Num(u128),
    Str(Vec<u8>),
    Name(String),
    Index(String, Box<Expr>),
    Call(String, Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    BitAnd,
    BitOr,
    BitXor,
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
    pub fn is_comparison(self) -> bool {
        matches!(self, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
    }

    pub fn is_logic(self) -> bool {
        matches!(self, BinOp::And | BinOp::Or)
    }
}

/// Words that cannot be used as names.
const KEYWORDS: &[&str] = &[
    "fn", "let", "const", "import", "if", "else", "while", "for", "return", "break", "continue", "true", "false",
];

/// Parse the text of one file. `name` is the file name, for error messages.
pub fn parse(name: &str, text: &str) -> Result<File, String> {
    let tokens = lex(name, text)?;
    let mut parser = Parser { file: name.to_string(), tokens, at: 0 };
    parser.file()
}

struct Parser {
    file: String,
    tokens: Vec<Token>,
    at: usize,
}

/// The operator for a compound assignment such as `+=`.
fn compound(p: &str) -> Option<BinOp> {
    Some(match p {
        "+=" => BinOp::Add,
        "-=" => BinOp::Sub,
        "*=" => BinOp::Mul,
        "/=" => BinOp::Div,
        "%=" => BinOp::Rem,
        "&=" => BinOp::BitAnd,
        "|=" => BinOp::BitOr,
        "^=" => BinOp::BitXor,
        "<<=" => BinOp::Shl,
        ">>=" => BinOp::Shr,
        _ => return None,
    })
}

/// The operator at the current token, and how tightly it binds (higher binds tighter).
fn binary_operator(p: &str) -> Option<(BinOp, u8)> {
    Some(match p {
        "||" => (BinOp::Or, 1),
        "&&" => (BinOp::And, 2),
        "|" => (BinOp::BitOr, 3),
        "^" => (BinOp::BitXor, 4),
        "&" => (BinOp::BitAnd, 5),
        "==" => (BinOp::Eq, 6),
        "!=" => (BinOp::Ne, 6),
        "<" => (BinOp::Lt, 7),
        "<=" => (BinOp::Le, 7),
        ">" => (BinOp::Gt, 7),
        ">=" => (BinOp::Ge, 7),
        "<<" => (BinOp::Shl, 8),
        ">>" => (BinOp::Shr, 8),
        "+" => (BinOp::Add, 9),
        "-" => (BinOp::Sub, 9),
        "*" => (BinOp::Mul, 10),
        "/" => (BinOp::Div, 10),
        "%" => (BinOp::Rem, 10),
        _ => return None,
    })
}

impl Parser {
    fn tok(&self) -> &Tok {
        &self.tokens[self.at].tok
    }

    fn line(&self) -> usize {
        self.tokens[self.at].line
    }

    /// Move past the current token. The end of the file stays where it is.
    fn bump(&mut self) {
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
    }

    fn fail<T>(&self, message: impl AsRef<str>) -> Result<T, String> {
        Err(format!("{}:{}: {}", self.file, self.line(), message.as_ref()))
    }

    fn is_punct(&self, p: &str) -> bool {
        matches!(self.tok(), Tok::Punct(q) if *q == p)
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.tok(), Tok::Ident(x) if x == w)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is_punct(p) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Result<(), String> {
        if self.eat(p) {
            Ok(())
        } else {
            let found = self.describe();
            self.fail(format!("expected '{p}' but found {found}"))
        }
    }

    fn describe(&self) -> String {
        match self.tok() {
            Tok::Ident(w) => format!("'{w}'"),
            Tok::Num(n) => n.to_string(),
            Tok::Str(_) => "text".into(),
            Tok::Punct(p) => format!("'{p}'"),
            Tok::Directive(d, _) => format!(".{d}"),
            Tok::End => "the end of the file".into(),
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.tok().clone() {
            Tok::Ident(w) if !KEYWORDS.contains(&w.as_str()) => {
                self.bump();
                Ok(w)
            }
            _ => {
                let found = self.describe();
                self.fail(format!("expected a name but found {found}"))
            }
        }
    }

    fn file(&mut self) -> Result<File, String> {
        let mut directives = Vec::new();
        let mut items = Vec::new();
        loop {
            let line = self.line();
            let kind = match self.tok().clone() {
                Tok::End => break,
                Tok::Directive(name, arg) => {
                    if !items.is_empty() {
                        return self.fail("a directive such as .bits must come before the first function or variable");
                    }
                    self.bump();
                    directives.push(Directive { name, arg, line });
                    continue;
                }
                Tok::Ident(word) => match word.as_str() {
                    "import" => {
                        self.bump();
                        let path = match self.tok().clone() {
                            Tok::Str(bytes) => {
                                self.bump();
                                String::from_utf8_lossy(&bytes).into_owned()
                            }
                            _ => return self.fail("import needs a file name in quotes, like import \"util.t\";"),
                        };
                        self.expect(";")?;
                        ItemKind::Import(path)
                    }
                    "const" => {
                        self.bump();
                        let name = self.name()?;
                        self.expect("=")?;
                        let value = self.expr()?;
                        self.expect(";")?;
                        ItemKind::Const(name, value)
                    }
                    "let" => {
                        self.bump();
                        let name = self.name()?;
                        let size = if self.eat("[") {
                            let size = self.expr()?;
                            self.expect("]")?;
                            Some(size)
                        } else {
                            None
                        };
                        let init = if self.eat("=") { Some(self.expr()?) } else { None };
                        self.expect(";")?;
                        ItemKind::Global { name, size, init }
                    }
                    "fn" => {
                        self.bump();
                        let name = self.name()?;
                        self.expect("(")?;
                        let mut params = Vec::new();
                        if !self.is_punct(")") {
                            loop {
                                params.push(self.name()?);
                                if !self.eat(",") {
                                    break;
                                }
                            }
                        }
                        self.expect(")")?;
                        let body = self.block()?;
                        ItemKind::Function(Function { name, params, body })
                    }
                    _ => return self.fail(format!("expected import, const, let or fn but found '{word}'")),
                },
                _ => {
                    let found = self.describe();
                    return self.fail(format!("expected import, const, let or fn but found {found}"));
                }
            };
            items.push(Item { line, kind });
        }
        Ok(File { name: self.file.clone(), directives, items })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect("{")?;
        let mut body = Vec::new();
        while !self.is_punct("}") {
            if matches!(self.tok(), Tok::End) {
                return self.fail("a '{' is never closed");
            }
            body.push(self.statement()?);
        }
        self.bump();
        Ok(body)
    }

    fn statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let kind = match self.tok().clone() {
            Tok::Punct("{") => StmtKind::Block(self.block()?),
            Tok::Ident(word) => match word.as_str() {
                "if" => return self.if_statement(),
                "for" => return self.for_statement(),
                "while" => {
                    self.bump();
                    let cond = self.expr()?;
                    let body = self.block()?;
                    StmtKind::While(cond, body)
                }
                "return" => {
                    self.bump();
                    let value = if self.is_punct(";") { None } else { Some(self.expr()?) };
                    self.expect(";")?;
                    StmtKind::Return(value)
                }
                "break" => {
                    self.bump();
                    self.expect(";")?;
                    StmtKind::Break
                }
                "continue" => {
                    self.bump();
                    self.expect(";")?;
                    StmtKind::Continue
                }
                "let" => {
                    let stmt = self.let_statement()?;
                    self.expect(";")?;
                    return Ok(stmt);
                }
                _ => {
                    let stmt = self.simple()?;
                    self.expect(";")?;
                    return Ok(stmt);
                }
            },
            _ => {
                let stmt = self.simple()?;
                self.expect(";")?;
                return Ok(stmt);
            }
        };
        Ok(Stmt { line, kind })
    }

    /// `let name = value` without the semicolon.
    fn let_statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        self.bump();
        let name = self.name()?;
        if self.is_punct("[") {
            return self.fail("arrays are declared at the top of the file, like: let buf[10];");
        }
        let init = if self.eat("=") { Some(self.expr()?) } else { None };
        Ok(Stmt { line, kind: StmtKind::Let(name, init) })
    }

    /// An assignment or a plain expression, without the semicolon.
    fn simple(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        let target = self.expr()?;
        let assign = match self.tok().clone() {
            Tok::Punct("=") => Some(None),
            Tok::Punct(p) => compound(p).map(Some),
            _ => None,
        };
        match assign {
            None => Ok(Stmt { line, kind: StmtKind::Expr(target) }),
            Some(op) => {
                if !matches!(target.kind, ExprKind::Name(_) | ExprKind::Index(..)) {
                    return self.fail("only a variable or an array element can be given a value");
                }
                self.bump();
                let value = self.expr()?;
                Ok(Stmt { line, kind: StmtKind::Assign { target, op, value } })
            }
        }
    }

    fn if_statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        self.bump();
        let cond = self.expr()?;
        let then = self.block()?;
        let otherwise = if self.is_word("else") {
            self.bump();
            if self.is_word("if") {
                vec![self.if_statement()?]
            } else {
                self.block()?
            }
        } else {
            Vec::new()
        };
        Ok(Stmt { line, kind: StmtKind::If(cond, then, otherwise) })
    }

    fn for_statement(&mut self) -> Result<Stmt, String> {
        let line = self.line();
        self.bump();
        self.expect("(")?;
        let init = if self.is_punct(";") {
            None
        } else if self.is_word("let") {
            Some(Box::new(self.let_statement()?))
        } else {
            Some(Box::new(self.simple()?))
        };
        self.expect(";")?;
        let cond = if self.is_punct(";") { None } else { Some(self.expr()?) };
        self.expect(";")?;
        let step = if self.is_punct(")") { None } else { Some(Box::new(self.simple()?)) };
        self.expect(")")?;
        let body = self.block()?;
        Ok(Stmt { line, kind: StmtKind::For { init, cond, step, body } })
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.binary(1)
    }

    /// Operators with a binding power of at least `min`, by precedence climbing.
    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut left = self.unary()?;
        loop {
            let (op, power) = match self.tok() {
                Tok::Punct(p) => match binary_operator(p) {
                    Some(found) => found,
                    None => break,
                },
                _ => break,
            };
            if power < min {
                break;
            }
            let line = self.line();
            self.bump();
            let right = self.binary(power + 1)?;
            left = Expr { line, kind: ExprKind::Binary(op, Box::new(left), Box::new(right)) };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        let op = match self.tok() {
            Tok::Punct("-") => Some(UnOp::Neg),
            Tok::Punct("!") => Some(UnOp::Not),
            Tok::Punct("~") => Some(UnOp::BitNot),
            _ => None,
        };
        match op {
            Some(op) => {
                self.bump();
                let inner = self.unary()?;
                Ok(Expr { line, kind: ExprKind::Unary(op, Box::new(inner)) })
            }
            None => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        let kind = match self.tok().clone() {
            Tok::Num(n) => {
                self.bump();
                ExprKind::Num(n)
            }
            Tok::Str(bytes) => {
                self.bump();
                ExprKind::Str(bytes)
            }
            Tok::Ident(word) if word == "true" || word == "false" => {
                self.bump();
                ExprKind::Num((word == "true") as u128)
            }
            Tok::Ident(_) => {
                let name = self.name()?;
                if self.eat("(") {
                    let mut args = Vec::new();
                    if !self.is_punct(")") {
                        loop {
                            args.push(self.expr()?);
                            if !self.eat(",") {
                                break;
                            }
                        }
                    }
                    self.expect(")")?;
                    ExprKind::Call(name, args)
                } else if self.eat("[") {
                    let index = self.expr()?;
                    self.expect("]")?;
                    ExprKind::Index(name, Box::new(index))
                } else {
                    ExprKind::Name(name)
                }
            }
            Tok::Punct("(") => {
                self.bump();
                let inner = self.expr()?;
                self.expect(")")?;
                return Ok(inner);
            }
            _ => {
                let found = self.describe();
                return self.fail(format!("expected a value but found {found}"));
            }
        };
        Ok(Expr { line, kind })
    }
}
