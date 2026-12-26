//! Turns the syntax tree into TransistorCPU assembly.
//!
//! Every expression leaves its value in r0. Other values that must survive a
//! step (the left side of a sum, say) are pushed on the stack, so a call in
//! the middle of an expression cannot disturb them.
//!
//! A function's stack frame, from sp upwards:
//!   sp+0 .. sp+L-1   the locals (L = the number of `let`s in the function)
//!   sp+L             the return address, pushed by the prologue
//!   sp+L+1 ..        the arguments; the last one is nearest the return address
//! Temporaries pushed during an expression sit above sp, so every offset is
//! corrected by `pushed`, the number of words pushed so far.
//!
//! All values are unsigned numbers `bits` wide, and wrap around on overflow.
//! Comparisons are unsigned too.

use super::parser::{BinOp, Expr, ExprKind, File, Function, ItemKind, Stmt, StmtKind, UnOp};
use crate::asm::max_value;
use std::collections::HashMap;

type Res<T> = Result<T, String>;

/// Names of the built-in functions. They cannot be redefined.
const BUILTINS: &[&str] = &["putc", "putn", "puts", "getc", "pollc", "input", "sleep", "exit", "peek", "poke"];

/// Multiply r0 by r1, leaving the product in r0. Uses r2 and r3.
const RT_MUL: &str = "rt_mul:
    mov r2, r0
    mov r3, r1
    mov r0, #0
rt_mul_loop:
    cbz r3, rt_mul_end
    tst r3, #1
    beq rt_mul_skip
    add r0, r0, r2
rt_mul_skip:
    lsr r3, r3, #1
    lsl r2, r2, #1
    b rt_mul_loop
rt_mul_end:
    ret
";

/// Divide r0 by r1: the quotient goes to r0 and the remainder to r1. Uses r2
/// and r3. Dividing by zero prints a message (`message` is its string) and stops.
fn rt_div(message: usize) -> String {
    format!(
        "rt_div:
    cbnz r1, rt_div_go
    mov a0, #str_{message}
    bl rt_puts
    hlt
rt_div_go:
    mov r2, #0
    mov r3, #bits
rt_div_loop:
    adds r0, r0, r0
    adcs r2, r2, r2
    bhs rt_div_sub
    cmp r2, r1
    blo rt_div_next
rt_div_sub:
    sub r2, r2, r1
    orr r0, r0, #1
rt_div_next:
    sub r3, r3, #1
    cbnz r3, rt_div_loop
    mov r1, r2
    ret
"
    )
}

/// Print the text at a0, one character per word, up to a 0. Uses a1.
const RT_PUTS: &str = "rt_puts:
    ldr a1, [a0]
    cbz a1, rt_puts_end
    putc a1
    add a0, a0, #1
    b rt_puts
rt_puts_end:
    ret
";

/// A local variable or a parameter.
#[derive(Clone, Copy)]
enum Var {
    Local(usize),
    Param(usize),
}

/// A value that can be loaded into a register without any other code.
enum Source {
    Value(u128),
    Var(Var),
    /// A global variable: its value.
    Global(String),
    /// A global array: its address.
    Address(String),
}

/// The second operand of an instruction.
enum Operand {
    Imm(u16),
    Reg,
}

impl Operand {
    /// The operand as assembly text: `#5`, or `r1` for the register.
    fn text(&self) -> String {
        match self {
            Operand::Imm(n) => format!("#{n}"),
            Operand::Reg => "r1".into(),
        }
    }
}

struct Generator {
    bits: usize,
    consts: HashMap<String, u128>,
    /// Globals: true for an array, false for a single value.
    globals: HashMap<String, bool>,
    /// Functions: the number of arguments each takes.
    functions: HashMap<String, usize>,
    /// Text from double quotes, kept for the data section.
    strings: Vec<Vec<u8>>,
    /// The code of every function so far.
    text: String,
    /// The code of the function being written.
    body: String,
    /// Global variables, in the data section.
    data: String,
    labels: usize,
    uses_mul: bool,
    uses_div: bool,
    uses_puts: bool,
    /// The file being compiled, for error messages.
    file: String,
    // the function being written
    scopes: Vec<Vec<(String, Var)>>,
    params: usize,
    locals: usize,
    next_local: usize,
    pushed: usize,
    /// (break label, continue label) of each enclosing loop.
    loops: Vec<(String, String)>,
    /// Where `return` jumps: the epilogue of the function.
    ret: String,
}

/// Write the assembly for `files` (the main file last). `program` is the
/// name of the program, for the comment at the top.
pub fn generate(bits: usize, files: &[File], ram: Option<u64>, program: &str) -> Res<String> {
    let mut gen = Generator {
        bits,
        consts: HashMap::new(),
        globals: HashMap::new(),
        functions: HashMap::new(),
        strings: Vec::new(),
        text: String::new(),
        body: String::new(),
        data: String::new(),
        labels: 0,
        uses_mul: false,
        uses_div: false,
        uses_puts: false,
        file: String::new(),
        scopes: Vec::new(),
        params: 0,
        locals: 0,
        next_local: 0,
        pushed: 0,
        loops: Vec::new(),
        ret: String::new(),
    };
    gen.declare(files)?;
    match gen.functions.get("main") {
        Some(0) => {}
        Some(_) => return Err(format!("{program}: main takes no values, so write fn main() {{ ... }}")),
        None => return Err(format!("{program}: a program needs a function fn main() {{ ... }}")),
    }
    for file in files {
        gen.file = file.name.clone();
        for item in &file.items {
            if let ItemKind::Function(function) = &item.kind {
                gen.function(function, item.line)?;
            }
        }
    }
    gen.runtime();

    let mut out = format!("; {program}: generated by TLANG\n.bits {bits}\n");
    if let Some(ram) = ram {
        out += &format!(".ram {ram}\n");
    }
    out += "bl f_main\nhlt\n";
    out += &gen.text;
    out += ".data\n";
    out += &gen.data;
    for (id, bytes) in gen.strings.iter().enumerate() {
        let words: Vec<String> = bytes.iter().map(u8::to_string).chain(["0".to_string()]).collect();
        out += &format!("str_{id}: .word {}\n", words.join(", "));
    }
    Ok(out)
}

/// The number of `let`s in a body, nested ones included. Each one gets a
/// stack slot, so the frame size is known before the body is written.
fn count_lets(body: &[Stmt]) -> usize {
    body.iter()
        .map(|s| match &s.kind {
            StmtKind::Let(..) => 1,
            StmtKind::If(_, then, otherwise) => count_lets(then) + count_lets(otherwise),
            StmtKind::While(_, body) | StmtKind::Block(body) => count_lets(body),
            StmtKind::For { init, body, .. } => {
                init.as_deref().map_or(0, |s| count_lets(std::slice::from_ref(s))) + count_lets(body)
            }
            _ => 0,
        })
        .sum()
}

fn negate(condition: &'static str) -> &'static str {
    match condition {
        "eq" => "ne",
        "ne" => "eq",
        "lo" => "hs",
        "hs" => "lo",
        "ls" => "hi",
        _ => "ls",
    }
}

impl Generator {
    fn err<T>(&self, line: usize, message: impl Into<String>) -> Res<T> {
        Err(format!("{}:{}: {}", self.file, line, message.into()))
    }

    fn label(&mut self) -> String {
        self.labels += 1;
        format!("L{}", self.labels)
    }

    fn here(&mut self, label: &str) {
        self.body.push_str(label);
        self.body.push_str(":\n");
    }

    fn ins(&mut self, text: impl AsRef<str>) {
        self.body.push_str("    ");
        self.body.push_str(text.as_ref());
        self.body.push('\n');
    }

    fn push_r0(&mut self) {
        self.ins("push {r0}");
        self.pushed += 1;
    }

    fn pop_into(&mut self, reg: &str) {
        self.ins(format!("pop {{{reg}}}"));
        self.pushed -= 1;
    }

    fn string(&mut self, bytes: Vec<u8>) -> usize {
        self.strings.push(bytes);
        self.strings.len() - 1
    }

    /// Where a variable is, relative to sp, at this point of the function.
    fn offset(&self, var: Var) -> usize {
        match var {
            Var::Local(slot) => slot + self.pushed,
            Var::Param(index) => self.locals + self.params - index + self.pushed,
        }
    }

    fn lookup(&self, name: &str) -> Option<Var> {
        for scope in self.scopes.iter().rev() {
            if let Some((_, var)) = scope.iter().rev().find(|(n, _)| n == name) {
                return Some(*var);
            }
        }
        None
    }

    // ----- top level

    /// Record every constant, global and function, so that code can use them
    /// whatever order they appear in. Constants are worked out now.
    fn declare(&mut self, files: &[File]) -> Res<()> {
        for file in files {
            self.file = file.name.clone();
            for item in &file.items {
                let line = item.line;
                match &item.kind {
                    ItemKind::Import(_) => {}
                    ItemKind::Const(name, value) => {
                        self.check_new(name, line)?;
                        let value = self.const_value(value)?;
                        self.consts.insert(name.clone(), value);
                    }
                    ItemKind::Global { name, size, init } => {
                        self.check_new(name, line)?;
                        match size {
                            Some(size) => {
                                let count = self.const_value(size)?;
                                if count == 0 {
                                    return self.err(line, "an array needs at least one element");
                                }
                                self.globals.insert(name.clone(), true);
                                self.data += &format!("g_{name}: .space {count}\n");
                            }
                            None => {
                                let value = match init {
                                    Some(e) => self.const_value(e)?,
                                    None => 0,
                                };
                                self.globals.insert(name.clone(), false);
                                self.data += &format!("g_{name}: .word {value}\n");
                            }
                        }
                    }
                    ItemKind::Function(function) => {
                        self.check_new(&function.name, line)?;
                        self.functions.insert(function.name.clone(), function.params.len());
                    }
                }
            }
        }
        Ok(())
    }

    fn check_new(&self, name: &str, line: usize) -> Res<()> {
        if BUILTINS.contains(&name) {
            return self.err(line, format!("'{name}' is the name of a built-in function"));
        }
        if self.consts.contains_key(name) || self.globals.contains_key(name) || self.functions.contains_key(name) {
            return self.err(line, format!("'{name}' is defined twice"));
        }
        Ok(())
    }

    /// The value of a constant expression, in `bits` bits.
    fn const_value(&self, e: &Expr) -> Res<u128> {
        let mask = max_value(self.bits);
        Ok(match &e.kind {
            ExprKind::Num(n) => {
                if *n > mask {
                    return self.err(e.line, format!("{n} does not fit in {} bits", self.bits));
                }
                *n
            }
            ExprKind::Name(name) => match self.consts.get(name) {
                Some(value) => *value,
                None => return self.err(e.line, format!("'{name}' is not a constant")),
            },
            ExprKind::Unary(op, x) => {
                let x = self.const_value(x)?;
                match op {
                    UnOp::Neg => x.wrapping_neg() & mask,
                    UnOp::BitNot => !x & mask,
                    UnOp::Not => (x == 0) as u128,
                }
            }
            ExprKind::Binary(op, l, r) => {
                let (a, b) = (self.const_value(l)?, self.const_value(r)?);
                self.fold(*op, a, b, e.line)?
            }
            _ => return self.err(e.line, "this is not a constant"),
        })
    }

    fn fold(&self, op: BinOp, a: u128, b: u128, line: usize) -> Res<u128> {
        let mask = max_value(self.bits);
        Ok(match op {
            BinOp::Add => a.wrapping_add(b) & mask,
            BinOp::Sub => a.wrapping_sub(b) & mask,
            BinOp::Mul => a.wrapping_mul(b) & mask,
            BinOp::Div | BinOp::Rem if b == 0 => return self.err(line, "divide by zero in a constant"),
            BinOp::Div => a / b,
            BinOp::Rem => a % b,
            BinOp::Shl => if b >= 128 { 0 } else { (a << b) & mask },
            BinOp::Shr => if b >= 128 { 0 } else { a >> b },
            BinOp::BitAnd => a & b,
            BinOp::BitOr => a | b,
            BinOp::BitXor => a ^ b,
            BinOp::Eq => (a == b) as u128,
            BinOp::Ne => (a != b) as u128,
            BinOp::Lt => (a < b) as u128,
            BinOp::Le => (a <= b) as u128,
            BinOp::Gt => (a > b) as u128,
            BinOp::Ge => (a >= b) as u128,
            BinOp::And => (a != 0 && b != 0) as u128,
            BinOp::Or => (a != 0 || b != 0) as u128,
        })
    }

    // ----- functions

    fn function(&mut self, function: &Function, line: usize) -> Res<()> {
        self.body.clear();
        self.params = function.params.len();
        self.locals = count_lets(&function.body);
        self.next_local = 0;
        self.pushed = 0;
        self.loops.clear();
        self.ret = self.label();
        let mut params: Vec<(String, Var)> = Vec::new();
        for (index, name) in function.params.iter().enumerate() {
            if params.iter().any(|(n, _)| n == name) {
                return self.err(line, format!("parameter '{name}' is given twice"));
            }
            params.push((name.clone(), Var::Param(index)));
        }
        self.scopes = vec![params];
        self.block(&function.body)?;
        self.ins("mov r0, #0");
        let ret = self.ret.clone();
        self.here(&ret);
        if self.locals > 0 {
            self.ins(format!("add sp, sp, #{}", self.locals));
        }
        self.ins("pop {pc}");

        let mut code = format!("f_{}:\n    push {{lr}}\n", function.name);
        if self.locals > 0 {
            code += &format!("    sub sp, sp, #{}\n", self.locals);
        }
        code += &self.body;
        self.text += &code;
        Ok(())
    }

    /// The runtime routines the program needs. They go after the functions.
    fn runtime(&mut self) {
        if self.uses_div {
            self.uses_puts = true;
        }
        if self.uses_mul {
            self.text += RT_MUL;
        }
        if self.uses_div {
            let message = self.string(b"Divide by zero\n".to_vec());
            self.text += &rt_div(message);
        }
        if self.uses_puts {
            self.text += RT_PUTS;
        }
    }

    // ----- statements

    fn block(&mut self, body: &[Stmt]) -> Res<()> {
        self.scopes.push(Vec::new());
        for stmt in body {
            self.stmt(stmt)?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn stmt(&mut self, stmt: &Stmt) -> Res<()> {
        let line = stmt.line;
        match &stmt.kind {
            StmtKind::Let(name, init) => {
                if self.scopes.last().is_some_and(|scope| scope.iter().any(|(n, _)| n == name)) {
                    return self.err(line, format!("'{name}' is already defined here"));
                }
                match init {
                    Some(e) => self.expr(e)?,
                    None => self.ins("mov r0, #0"),
                }
                let slot = self.next_local;
                self.next_local += 1;
                let offset = self.offset(Var::Local(slot));
                self.ins(format!("str r0, [sp, #{offset}]"));
                if let Some(scope) = self.scopes.last_mut() {
                    scope.push((name.clone(), Var::Local(slot)));
                }
            }
            StmtKind::Assign { target, op, value } => self.assign(target, *op, value, line)?,
            StmtKind::Expr(e) => self.expr(e)?,
            StmtKind::If(cond, then, otherwise) => {
                let other = self.label();
                self.jump_if(cond, &other, false)?;
                self.block(then)?;
                if otherwise.is_empty() {
                    self.here(&other);
                } else {
                    let end = self.label();
                    self.ins(format!("b {end}"));
                    self.here(&other);
                    self.block(otherwise)?;
                    self.here(&end);
                }
            }
            StmtKind::While(cond, body) => {
                let top = self.label();
                let end = self.label();
                self.here(&top);
                self.jump_if(cond, &end, false)?;
                self.loops.push((end.clone(), top.clone()));
                self.block(body)?;
                self.loops.pop();
                self.ins(format!("b {top}"));
                self.here(&end);
            }
            StmtKind::For { init, cond, step, body } => {
                self.scopes.push(Vec::new());
                if let Some(init) = init {
                    self.stmt(init)?;
                }
                let top = self.label();
                let next = self.label();
                let end = self.label();
                self.here(&top);
                if let Some(cond) = cond {
                    self.jump_if(cond, &end, false)?;
                }
                self.loops.push((end.clone(), next.clone()));
                self.block(body)?;
                self.loops.pop();
                self.here(&next);
                if let Some(step) = step {
                    self.stmt(step)?;
                }
                self.ins(format!("b {top}"));
                self.here(&end);
                self.scopes.pop();
            }
            StmtKind::Break => match self.loops.last().map(|(end, _)| end.clone()) {
                Some(end) => self.ins(format!("b {end}")),
                None => return self.err(line, "break is only allowed inside a loop"),
            },
            StmtKind::Continue => match self.loops.last().map(|(_, next)| next.clone()) {
                Some(next) => self.ins(format!("b {next}")),
                None => return self.err(line, "continue is only allowed inside a loop"),
            },
            StmtKind::Return(value) => {
                match value {
                    Some(e) => self.expr(e)?,
                    None => self.ins("mov r0, #0"),
                }
                let ret = self.ret.clone();
                self.ins(format!("b {ret}"));
            }
            StmtKind::Block(body) => self.block(body)?,
        }
        Ok(())
    }

    fn assign(&mut self, target: &Expr, op: Option<BinOp>, value: &Expr, line: usize) -> Res<()> {
        // `x += e` means `x = x + e`
        let combined;
        let value = match op {
            Some(op) => {
                combined = Expr {
                    line,
                    kind: ExprKind::Binary(op, Box::new(target.clone()), Box::new(value.clone())),
                };
                &combined
            }
            None => value,
        };
        match &target.kind {
            ExprKind::Name(name) => {
                if let Some(var) = self.lookup(name) {
                    self.expr(value)?;
                    let offset = self.offset(var);
                    self.ins(format!("str r0, [sp, #{offset}]"));
                } else if self.globals.get(name) == Some(&false) {
                    self.expr(value)?;
                    self.ins(format!("mov a0, #g_{name}"));
                    self.ins("str r0, [a0]");
                } else {
                    return self.err(line, format!("'{name}' cannot be given a value"));
                }
            }
            ExprKind::Index(name, index) => {
                if self.globals.get(name) != Some(&true) {
                    return self.err(line, format!("'{name}' is not an array"));
                }
                self.expr(index)?;
                self.push_r0();
                self.expr(value)?;
                self.pop_into("r1");
                self.ins("mov a2, r1");
                self.ins(format!("str r0, [a2, #g_{name}]"));
            }
            _ => return self.err(line, "only a variable or an array element can be given a value"),
        }
        Ok(())
    }

    // ----- expressions

    /// Evaluate `e` into r0.
    fn expr(&mut self, e: &Expr) -> Res<()> {
        let line = e.line;
        match &e.kind {
            ExprKind::Num(_) | ExprKind::Name(_) => {
                let source = self.source(e)?.expect("a number or a name always has a source");
                self.load("r0", source, line)
            }
            ExprKind::Str(_) => self.err(line, "text in quotes can only be used with puts()"),
            ExprKind::Index(name, index) => {
                if self.globals.get(name) != Some(&true) {
                    return self.err(line, format!("'{name}' is not an array"));
                }
                self.expr(index)?;
                self.ins("mov a2, r0");
                self.ins(format!("ldr r0, [a2, #g_{name}]"));
                Ok(())
            }
            ExprKind::Call(name, args) => self.call(name, args, line),
            ExprKind::Unary(UnOp::Neg, x) => {
                self.expr(x)?;
                self.ins("rsb r0, r0, #0");
                Ok(())
            }
            ExprKind::Unary(UnOp::BitNot, x) => {
                self.expr(x)?;
                self.ins("mvn r0, r0");
                Ok(())
            }
            ExprKind::Unary(UnOp::Not, _) => self.truth(e),
            ExprKind::Binary(op, l, r) => {
                if op.is_comparison() || op.is_logic() {
                    return self.truth(e);
                }
                self.expr(l)?;
                let immediate = matches!(
                    op,
                    BinOp::Add | BinOp::Sub | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
                );
                let operand = self.operand(r, immediate)?;
                self.arith(*op, operand)
            }
        }
    }

    /// What `e` is, if it needs no code to compute.
    fn source(&self, e: &Expr) -> Res<Option<Source>> {
        Ok(match &e.kind {
            ExprKind::Num(n) => Some(Source::Value(*n)),
            ExprKind::Name(name) => Some(if let Some(var) = self.lookup(name) {
                Source::Var(var)
            } else if let Some(value) = self.consts.get(name) {
                Source::Value(*value)
            } else if let Some(&array) = self.globals.get(name) {
                if array {
                    Source::Address(name.clone())
                } else {
                    Source::Global(name.clone())
                }
            } else {
                return self.err(e.line, format!("'{name}' is not defined"));
            }),
            _ => None,
        })
    }

    fn load(&mut self, reg: &str, source: Source, line: usize) -> Res<()> {
        match source {
            Source::Value(n) => {
                if n > max_value(self.bits) {
                    return self.err(line, format!("{n} does not fit in {} bits", self.bits));
                }
                if n <= 0xffff {
                    self.ins(format!("mov {reg}, #{n}"));
                } else {
                    self.ins(format!("ldr {reg}, ={n}"));
                }
            }
            Source::Var(var) => {
                let offset = self.offset(var);
                self.ins(format!("ldr {reg}, [sp, #{offset}]"));
            }
            Source::Global(name) => {
                self.ins(format!("mov a0, #g_{name}"));
                self.ins(format!("ldr {reg}, [a0]"));
            }
            Source::Address(name) => self.ins(format!("mov {reg}, #g_{name}")),
        }
        Ok(())
    }

    /// The right-hand operand of an instruction whose left side is in r0.
    /// A small number is used as it is if `immediate`; anything else is put
    /// in r1, by way of the stack when it needs code to compute.
    fn operand(&mut self, r: &Expr, immediate: bool) -> Res<Operand> {
        if let Some(source) = self.source(r)? {
            if let (true, Source::Value(n)) = (immediate, &source) {
                if *n <= 0xffff && *n <= max_value(self.bits) {
                    return Ok(Operand::Imm(*n as u16));
                }
            }
            self.load("r1", source, r.line)?;
            return Ok(Operand::Reg);
        }
        self.push_r0();
        self.expr(r)?;
        self.ins("mov r1, r0");
        self.pop_into("r0");
        Ok(Operand::Reg)
    }

    /// r0 = r0 `op` operand.
    fn arith(&mut self, op: BinOp, operand: Operand) -> Res<()> {
        let text = operand.text();
        match op {
            BinOp::Add => self.ins(format!("add r0, r0, {text}")),
            BinOp::Sub => self.ins(format!("sub r0, r0, {text}")),
            BinOp::BitAnd => self.ins(format!("and r0, r0, {text}")),
            BinOp::BitOr => self.ins(format!("orr r0, r0, {text}")),
            BinOp::BitXor => self.ins(format!("eor r0, r0, {text}")),
            BinOp::Shl => self.ins(format!("lsl r0, r0, {text}")),
            BinOp::Shr => self.ins(format!("lsr r0, r0, {text}")),
            BinOp::Mul => {
                self.uses_mul = true;
                self.ins("bl rt_mul");
            }
            BinOp::Div | BinOp::Rem => {
                self.uses_div = true;
                self.ins("bl rt_div");
                if op == BinOp::Rem {
                    self.ins("mov r0, r1");
                }
            }
            _ => unreachable!("comparisons and logic go through truth()"),
        }
        Ok(())
    }

    /// A true-or-false expression, as 1 or 0 in r0.
    fn truth(&mut self, e: &Expr) -> Res<()> {
        let no = self.label();
        let end = self.label();
        self.jump_if(e, &no, false)?;
        self.ins("mov r0, #1");
        self.ins(format!("b {end}"));
        self.here(&no);
        self.ins("mov r0, #0");
        self.here(&end);
        Ok(())
    }

    /// Compare r0 with the right-hand side. Returns the condition that is
    /// true when the comparison holds.
    fn compare(&mut self, op: BinOp, l: &Expr, r: &Expr) -> Res<&'static str> {
        self.expr(l)?;
        let operand = self.operand(r, true)?;
        self.ins(format!("cmp r0, {}", operand.text()));
        Ok(match op {
            BinOp::Eq => "eq",
            BinOp::Ne => "ne",
            BinOp::Lt => "lo",
            BinOp::Le => "ls",
            BinOp::Gt => "hi",
            _ => "hs",
        })
    }

    /// Jump to `label` if the truth of `e` equals `when`, else fall through.
    fn jump_if(&mut self, e: &Expr, label: &str, when: bool) -> Res<()> {
        match &e.kind {
            ExprKind::Unary(UnOp::Not, x) => self.jump_if(x, label, !when),
            ExprKind::Binary(BinOp::And, l, r) => {
                if when {
                    let skip = self.label();
                    self.jump_if(l, &skip, false)?;
                    self.jump_if(r, label, true)?;
                    self.here(&skip);
                } else {
                    self.jump_if(l, label, false)?;
                    self.jump_if(r, label, false)?;
                }
                Ok(())
            }
            ExprKind::Binary(BinOp::Or, l, r) => {
                if when {
                    self.jump_if(l, label, true)?;
                    self.jump_if(r, label, true)
                } else {
                    let skip = self.label();
                    self.jump_if(l, &skip, true)?;
                    self.jump_if(r, label, false)?;
                    self.here(&skip);
                    Ok(())
                }
            }
            ExprKind::Binary(op, l, r) if op.is_comparison() => {
                let condition = self.compare(*op, l, r)?;
                let condition = if when { condition } else { negate(condition) };
                self.ins(format!("b{condition} {label}"));
                Ok(())
            }
            _ => {
                self.expr(e)?;
                if when {
                    self.ins(format!("cbnz r0, {label}"));
                } else {
                    self.ins(format!("cbz r0, {label}"));
                }
                Ok(())
            }
        }
    }

    fn call(&mut self, name: &str, args: &[Expr], line: usize) -> Res<()> {
        if BUILTINS.contains(&name) {
            return self.builtin(name, args, line);
        }
        let Some(&arity) = self.functions.get(name) else {
            return self.err(line, format!("there is no function called '{name}'"));
        };
        if arity != args.len() {
            return self.err(line, format!("'{name}' takes {arity} value(s) but {} were given", args.len()));
        }
        for arg in args {
            self.expr(arg)?;
            self.push_r0();
        }
        self.ins(format!("bl f_{name}"));
        if !args.is_empty() {
            self.ins(format!("add sp, sp, #{}", args.len()));
            self.pushed -= args.len();
        }
        Ok(())
    }

    /// The built-in functions. Those with no value leave 0 in r0.
    fn builtin(&mut self, name: &str, args: &[Expr], line: usize) -> Res<()> {
        let wanted = match name {
            "getc" | "pollc" | "exit" => 0,
            "poke" => 2,
            _ => 1,
        };
        if args.len() != wanted {
            return self.err(line, format!("{name}() takes {wanted} value(s)"));
        }
        match name {
            "putc" => {
                self.expr(&args[0])?;
                self.ins("mov a1, r0");
                self.ins("putc a1");
                self.ins("mov r0, #0");
            }
            "putn" => {
                self.expr(&args[0])?;
                self.ins("putn r0");
                self.ins("mov r0, #0");
            }
            "puts" => {
                let ExprKind::Str(bytes) = &args[0].kind else {
                    return self.err(line, "puts() needs text in quotes, like puts(\"hello\")");
                };
                let id = self.string(bytes.clone());
                self.uses_puts = true;
                self.ins(format!("mov a0, #str_{id}"));
                self.ins("bl rt_puts");
                self.ins("mov r0, #0");
            }
            "getc" | "pollc" => {
                // a character, or 0 when there is none
                let ok = self.label();
                self.ins(format!("{name} a1"));
                self.ins(format!("bhs {ok}"));
                self.ins("mov a1, #0");
                self.here(&ok);
                self.ins("mov r0, a1");
            }
            "input" => match &args[0].kind {
                ExprKind::Num(n) if *n <= 0xffff => self.ins(format!("in r0, #{n}")),
                _ => {
                    self.expr(&args[0])?;
                    self.ins("mov a1, r0");
                    self.ins("in r0, a1");
                }
            },
            "sleep" => {
                self.expr(&args[0])?;
                self.ins("sleep r0");
                self.ins("mov r0, #0");
            }
            "exit" => self.ins("hlt"),
            "peek" => {
                self.expr(&args[0])?;
                self.ins("mov a2, r0");
                self.ins("ldr r0, [a2]");
            }
            "poke" => {
                self.expr(&args[0])?;
                self.push_r0();
                self.expr(&args[1])?;
                self.pop_into("r1");
                self.ins("mov a2, r1");
                self.ins("str r0, [a2]");
                self.ins("mov r0, #0");
            }
            _ => unreachable!("every built-in is listed in BUILTINS"),
        }
        Ok(())
    }
}
