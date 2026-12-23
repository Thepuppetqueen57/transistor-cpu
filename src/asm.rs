//! The assembler. Turns ARM-style assembly text into 32-bit instruction words
//! plus the initial contents of data memory.
//!
//! Instruction word:
//!   [31:26] opcode  [25] set flags  [24] immediate  [23:20] rn  [19:16] rd
//!   [15:0] immediate / branch target, or rm in [3:0]
//! For `b<cond>` the rd field holds the condition.

use crate::devices::{parse_size, MIN_RAM};
use std::collections::HashMap;

pub const OP_HLT: u32 = 0;
pub const OP_MOV: u32 = 1;
pub const OP_MVN: u32 = 2;
pub const OP_ADD: u32 = 3;
pub const OP_ADC: u32 = 4;
pub const OP_SUB: u32 = 5;
pub const OP_SBC: u32 = 6;
pub const OP_RSB: u32 = 7;
pub const OP_AND: u32 = 8;
pub const OP_ORR: u32 = 9;
pub const OP_EOR: u32 = 10;
pub const OP_BIC: u32 = 11;
pub const OP_LSL: u32 = 12;
pub const OP_LSR: u32 = 13;
pub const OP_ASR: u32 = 14;
pub const OP_CMP: u32 = 15;
pub const OP_CMN: u32 = 16;
pub const OP_TST: u32 = 17;
pub const OP_LDR: u32 = 18;
pub const OP_STR: u32 = 19;
pub const OP_B: u32 = 20;
pub const OP_BL: u32 = 21;
pub const OP_BX: u32 = 22;
pub const OP_CBZ: u32 = 23;
pub const OP_CBNZ: u32 = 24;
pub const OP_IN: u32 = 25;
pub const OP_PUTC: u32 = 26;
pub const OP_PUTN: u32 = 27;
pub const OP_GETC: u32 = 28;
pub const OP_POLLC: u32 = 29;
pub const OP_SLEEP: u32 = 30;
pub const OP_DLDR: u32 = 31;
pub const OP_DSTR: u32 = 32;
pub const OP_DLDRB: u32 = 33;
pub const OP_DSTRB: u32 = 34;
pub const OP_DSIZE: u32 = 35;
pub const OP_MSIZE: u32 = 36;
pub const OP_EXEC: u32 = 37;
pub const OP_HOST: u32 = 38;
pub const OP_INPUTS: u32 = 39;
pub const OP_COUNT: usize = 40;

pub const PC_BITS: usize = 11;
pub const PROGRAM_WORDS: usize = 1 << PC_BITS;
/// Width of the address registers a0-a5, sp and lr.
pub const ADDR_BITS: usize = 40;
/// The most data words a program can declare.
const DATA_WORDS: usize = 1 << 20;
pub const HLT_WORD: u32 = OP_HLT << 26;

pub const SP: u32 = 14;
pub const LR: u32 = 15;

/// Branch conditions; the position is the code the CPU uses.
const CONDITIONS: [&str; 15] = [
    "eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "al",
];

/// Largest number that fits in `bits` bits.
pub fn max_value(bits: usize) -> u128 {
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

/// An assembled program.
#[derive(Clone, Default)]
pub struct Program {
    /// The width from `.bits`: the narrowest CPU that can run this.
    pub bits: usize,
    /// `.raw`: deliver key presses one at a time, without echo.
    pub raw: bool,
    pub words: Vec<u32>,
    /// `.ram`: the least RAM, in bytes, the program needs.
    pub ram: u64,
    /// Initial contents of data memory, from address 0.
    pub data: Vec<u128>,
    /// `lines[address]` is (source line number, instruction text).
    pub lines: Vec<(usize, String)>,
}

struct Item {
    line: usize,
    mnemonic: String,
    operands: Vec<String>,
}

struct Names {
    labels: HashMap<String, u128>,
    constants: HashMap<String, u128>,
}

/// A number with a sign, so that any 128-bit value and `-1` both work.
#[derive(Clone, Copy)]
struct Value {
    negative: bool,
    size: u128,
}

impl Value {
    /// The bit pattern of this number in a `bits`-wide register.
    fn fit(self, bits: usize) -> Result<u128, String> {
        let max = max_value(bits);
        if !self.negative && self.size <= max {
            Ok(self.size)
        } else if self.negative && self.size <= max / 2 + 1 {
            Ok(self.size.wrapping_neg() & max)
        } else {
            let sign = if self.negative { "-" } else { "" };
            Err(format!("{sign}{} does not fit in {bits} bits", self.size))
        }
    }

    fn plain(self) -> Result<u128, String> {
        if self.negative {
            Err(format!("-{} is negative", self.size))
        } else {
            Ok(self.size)
        }
    }
}

/// Split at `separator`, ignoring separators inside quotes, [] or {}.
fn split_outside(text: &str, separator: char) -> Vec<String> {
    let mut parts = vec![String::new()];
    let (mut quote, mut depth, mut escaped) = (None, 0i32, false);
    for c in text.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c == '[' || c == '{' {
            depth += 1;
        } else if c == ']' || c == '}' {
            depth -= 1;
        } else if c == separator && depth == 0 {
            parts.push(String::new());
            continue;
        }
        parts.last_mut().unwrap().push(c);
    }
    parts.iter().map(|p| p.trim().to_string()).collect()
}

/// Turn the inside of a quoted string into bytes, handling `\n`, `\e` etc.
fn unescape(text: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            continue;
        }
        bytes.push(match chars.next() {
            Some('n') => b'\n',
            Some('t') => b'\t',
            Some('r') => b'\r',
            Some('e') => 27, // escape, for terminal colours and cursor moves
            Some('0') => 0,
            Some('\\') => b'\\',
            Some('\'') => b'\'',
            Some('"') => b'"',
            other => return Err(format!("unknown escape \\{}", other.unwrap_or(' '))),
        });
    }
    Ok(bytes)
}

fn atom(token: &str, names: &Names) -> Result<u128, String> {
    if let Some(&value) = names.labels.get(token).or_else(|| names.constants.get(token)) {
        return Ok(value);
    }
    if let Some(inner) = token.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        return match unescape(inner)?.as_slice() {
            [byte] => Ok(*byte as u128),
            _ => Err(format!("{token} is not a single character")),
        };
    }
    let lower = token.to_lowercase();
    let parsed = if let Some(hex) = lower.strip_prefix("0x") {
        u128::from_str_radix(hex, 16)
    } else if let Some(bin) = lower.strip_prefix("0b") {
        u128::from_str_radix(bin, 2)
    } else {
        lower.parse()
    };
    parsed.map_err(|_| format!("'{token}' is not a number or a known name"))
}

/// Evaluate things like `limbs*2+1`: numbers, characters and names joined by
/// `+`, `-` and `*` (multiplication first). A leading `#` is allowed.
fn evaluate(expr: &str, names: &Names) -> Result<Value, String> {
    let expr = expr.trim();
    let expr = expr.strip_prefix('#').unwrap_or(expr).trim();
    let mut terms: Vec<(bool, String)> = vec![(false, String::new())];
    let mut quoted = false;
    let mut escaped = false;
    for c in expr.chars() {
        let term = terms.last_mut().unwrap();
        if quoted {
            term.1.push(c);
            quoted = escaped || c != '\'';
            escaped = !escaped && c == '\\';
        } else if c == '\'' {
            quoted = true;
            term.1.push(c);
        } else if (c == '+' || c == '-') && !term.1.trim().is_empty() && !term.1.trim().ends_with('*') {
            terms.push((c == '-', String::new()));
        } else if c == '-' && term.1.trim().is_empty() {
            term.0 = !term.0;
        } else {
            term.1.push(c);
        }
    }
    let (mut plus, mut minus) = (0u128, 0u128);
    for (negative, term) in terms {
        let mut product = 1u128;
        for factor in split_outside(&term, '*') {
            if factor.is_empty() {
                return Err("a value is missing".into());
            }
            product = product.checked_mul(atom(&factor, names)?).ok_or("number too big")?;
        }
        let side = if negative { &mut minus } else { &mut plus };
        *side = side.checked_add(product).ok_or("number too big")?;
    }
    Ok(Value { negative: minus > plus, size: plus.abs_diff(minus) })
}

fn register(token: &str) -> Option<u32> {
    let token = token.trim().to_lowercase();
    match token.as_str() {
        "sp" => return Some(SP),
        "lr" => return Some(LR),
        _ => {}
    }
    let (kind, number) = (token.get(..1)?, token.get(1..)?.parse::<u32>().ok()?);
    match kind {
        "r" if number < 8 => Some(number),
        "a" if number < 6 => Some(8 + number),
        _ => None,
    }
}

fn need_register(token: &str) -> Result<u32, String> {
    register(token).ok_or_else(|| format!("'{token}' is not a register (r0-r7, a0-a5, sp, lr)"))
}

/// The registers in `{r0, r2-r4, lr}`.
fn register_list(token: &str) -> Result<Vec<String>, String> {
    let inner = token
        .strip_prefix('{')
        .and_then(|t| t.strip_suffix('}'))
        .ok_or("expected a register list like {r1, r2, lr}")?;
    let mut list = Vec::new();
    for part in inner.split(',').map(str::trim) {
        if part.eq_ignore_ascii_case("pc") {
            list.push("pc".to_string());
        } else if let Some((from, to)) = part.split_once('-') {
            let (from, to) = (need_register(from)?, need_register(to)?);
            if from > to || (from < 8) != (to < 8) {
                return Err(format!("bad register range '{part}'"));
            }
            for r in from..=to {
                list.push(register_name(r));
            }
        } else {
            list.push(register_name(need_register(part)?));
        }
    }
    Ok(list)
}

pub fn register_name(r: u32) -> String {
    match r {
        0..=7 => format!("r{r}"),
        SP => "sp".into(),
        LR => "lr".into(),
        _ => format!("a{}", r - 8),
    }
}

/// Turn pseudo-instructions into real ones (usually one, sometimes several).
fn expand(
    mnemonic: &str,
    ops: Vec<String>,
    names: &Names,
    bits: usize,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let make = |m: &str, a: &[&str]| (m.to_string(), a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    Ok(match (mnemonic, ops.as_slice()) {
        ("nop", []) => vec![make("mov", &["r0", "r0"])],
        ("ret", []) => vec![make("bx", &["lr"])],
        ("neg", [d, s]) => vec![make("rsb", &[d, s, "#0"])],
        ("push", [list]) => {
            let list = register_list(list)?;
            if list.iter().any(|r| r == "pc") {
                return Err("pc cannot be pushed".into());
            }
            let mut out = vec![make("sub", &["sp", "sp", &format!("#{}", list.len())])];
            for (i, r) in list.iter().enumerate() {
                out.push(make("str", &[r, &format!("[sp, #{i}]")]));
            }
            out
        }
        ("pop", [list]) => {
            let list = register_list(list)?;
            let returns = list.iter().any(|r| r == "pc");
            if returns && list.iter().any(|r| r == "lr") {
                return Err("pop cannot list both lr and pc".into());
            }
            let mut out = Vec::new();
            for (i, r) in list.iter().enumerate() {
                let r = if r == "pc" { "lr" } else { r };
                out.push(make("ldr", &[r, &format!("[sp, #{i}]")]));
            }
            out.push(make("add", &["sp", "sp", &format!("#{}", list.len())]));
            if returns {
                out.push(make("bx", &["lr"]));
            }
            out
        }
        // ldr rd, =value: build any constant, 16 bits at a time
        ("ldr", [d, v]) if v.starts_with('=') => {
            let rd = need_register(d)?;
            let expr = &v[1..];
            match evaluate(expr, names) {
                // a label that is not defined yet: an address, so one mov is enough
                Err(_) => vec![make("mov", &[d, expr])],
                Ok(value) => {
                    let value = value.fit(if rd < 8 { bits } else { ADDR_BITS })?;
                    let mut shift = 112;
                    while shift > 0 && value >> shift == 0 {
                        shift -= 16;
                    }
                    let mut out = vec![make("mov", &[d, &format!("#{}", value >> shift & 0xffff)])];
                    while shift > 0 {
                        shift -= 16;
                        out.push(make("lsl", &[d, d, "#16"]));
                        let part = value >> shift & 0xffff;
                        if part != 0 {
                            out.push(make("orr", &[d, d, &format!("#{part}")]));
                        }
                    }
                    out
                }
            }
        }
        _ => vec![(mnemonic.to_string(), ops)],
    })
}

const DATA_OPS: &[(&str, u32)] = &[
    ("add", OP_ADD),
    ("adc", OP_ADC),
    ("sub", OP_SUB),
    ("sbc", OP_SBC),
    ("rsb", OP_RSB),
    ("and", OP_AND),
    ("orr", OP_ORR),
    ("eor", OP_EOR),
    ("bic", OP_BIC),
    ("lsl", OP_LSL),
    ("lsr", OP_LSR),
    ("asr", OP_ASR),
];

struct Fields {
    op: u32,
    s: bool,
    imm: bool,
    rn: u32,
    rd: u32,
    low: u32,
}

impl Fields {
    fn word(&self) -> u32 {
        self.op << 26
            | (self.s as u32) << 25
            | (self.imm as u32) << 24
            | self.rn << 20
            | self.rd << 16
            | self.low
    }
}

/// Fill in the second operand: a register, or a number that fits 16 bits.
/// `width` is the width the instruction works at.
fn second(f: &mut Fields, token: &str, width: usize, names: &Names) -> Result<(), String> {
    if let Some(rm) = register(token) {
        f.low = rm;
        return Ok(());
    }
    let mut value = evaluate(token, names)?;
    // turn negative numbers into the matching opposite instruction
    if value.negative && width > 16 {
        let (op, size) = match f.op {
            OP_ADD => (OP_SUB, value.size),
            OP_SUB => (OP_ADD, value.size),
            OP_CMP => (OP_CMN, value.size),
            OP_MOV => (OP_MVN, value.size - 1),
            _ => return Err(format!("-{} is not allowed here; load it with ldr rd, =-{0}", value.size)),
        };
        f.op = op;
        value = Value { negative: false, size };
    }
    let pattern = value.fit(width)?;
    if pattern > 0xffff {
        return Err(format!("{pattern} is too big for one instruction; use ldr rd, ={pattern}"));
    }
    f.imm = true;
    f.low = pattern as u32;
    Ok(())
}

/// `[base]`, `[base, #offset]` or `[base, index]`.
fn address(f: &mut Fields, token: &str, names: &Names) -> Result<(), String> {
    let inner = token
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .ok_or_else(|| format!("expected an address like [a0] or [a0, #4], got '{token}'"))?;
    let parts = split_outside(inner, ',');
    f.rn = need_register(&parts[0])?;
    match parts.len() {
        1 => f.imm = true,
        2 => second(f, &parts[1], 16, names)?,
        _ => return Err(format!("too many parts in '{token}'")),
    }
    Ok(())
}

fn encode(item: &Item, names: &Names, bits: usize) -> Result<u32, String> {
    let m = item.mnemonic.as_str();
    let ops: Vec<&str> = item.operands.iter().map(String::as_str).collect();
    let mut f = Fields { op: 0, s: false, imm: false, rn: 0, rd: 0, low: 0 };
    let count = |n: usize| {
        if ops.len() == n {
            Ok(())
        } else {
            Err(format!("'{m}' needs {n} operand(s), found {}", ops.len()))
        }
    };
    let width = |r: u32| if r < 8 { bits } else { ADDR_BITS };
    let target = |token: &str| -> Result<u32, String> {
        let t = evaluate(token, names)?.plain()?;
        if t < PROGRAM_WORDS as u128 {
            Ok(t as u32)
        } else {
            Err(format!("address {t} is outside program memory"))
        }
    };

    // data processing, with an optional `s` to set the flags
    let found = DATA_OPS.iter().find(|(name, _)| m == *name || m.strip_suffix('s') == Some(*name));
    if let Some(&(name, op)) = found {
        if ops.len() != 2 && ops.len() != 3 {
            return Err(format!("'{m}' needs 2 or 3 operands"));
        }
        f.op = op;
        f.s = m != name;
        f.rd = need_register(ops[0])?;
        f.rn = if ops.len() == 3 { need_register(ops[1])? } else { f.rd };
        let w = width(f.rd);
        second(&mut f, ops[ops.len() - 1], w, names)?;
        return Ok(f.word());
    }
    match m {
        "mov" | "movs" | "mvn" | "mvns" => {
            count(2)?;
            f.op = if m.starts_with("mov") { OP_MOV } else { OP_MVN };
            f.s = m.ends_with('s');
            f.rd = need_register(ops[0])?;
            let w = width(f.rd);
            second(&mut f, ops[1], w, names)?;
        }
        "cmp" | "cmn" | "tst" => {
            count(2)?;
            f.op = match m {
                "cmp" => OP_CMP,
                "cmn" => OP_CMN,
                _ => OP_TST,
            };
            f.s = true;
            f.rd = need_register(ops[0])?;
            f.rn = f.rd;
            let w = width(f.rd);
            second(&mut f, ops[1], w, names)?;
        }
        "ldr" | "str" => {
            count(2)?;
            f.op = if m == "ldr" { OP_LDR } else { OP_STR };
            f.rd = need_register(ops[0])?;
            address(&mut f, ops[1], names)?;
        }
        "dldr" | "dstr" | "dldrb" | "dstrb" => {
            count(2)?;
            f.op = match m {
                "dldr" => OP_DLDR,
                "dstr" => OP_DSTR,
                "dldrb" => OP_DLDRB,
                _ => OP_DSTRB,
            };
            f.rd = need_register(ops[0])?;
            address(&mut f, ops[1], names)?;
        }
        "dsize" | "msize" => {
            count(1)?;
            f.op = if m == "dsize" { OP_DSIZE } else { OP_MSIZE };
            f.rd = need_register(ops[0])?;
        }
        "exec" => {
            count(3)?;
            f.op = OP_EXEC;
            f.rd = need_register(ops[0])?;
            f.rn = need_register(ops[1])?;
            second(&mut f, ops[2], 16, names)?;
        }
        "inputs" => {
            count(1)?;
            f.op = OP_INPUTS;
            f.rn = need_register(ops[0])?;
        }
        "host" => {
            count(2)?;
            f.op = OP_HOST;
            f.rd = need_register(ops[0])?;
            f.rn = need_register(ops[1])?;
        }
        "hlt" => count(0)?,
        "bl" => {
            count(1)?;
            f.op = OP_BL;
            f.rd = LR;
            f.low = target(ops[0])?;
        }
        "bx" => {
            count(1)?;
            f.op = OP_BX;
            f.low = need_register(ops[0])?;
        }
        "cbz" | "cbnz" => {
            count(2)?;
            f.op = if m == "cbz" { OP_CBZ } else { OP_CBNZ };
            f.rn = need_register(ops[0])?;
            f.low = target(ops[1])?;
        }
        "in" => {
            count(2)?;
            f.op = OP_IN;
            f.rd = need_register(ops[0])?;
            second(&mut f, ops[1], 16, names)?;
        }
        "putc" | "putn" | "sleep" => {
            count(1)?;
            f.op = match m {
                "putc" => OP_PUTC,
                "putn" => OP_PUTN,
                _ => OP_SLEEP,
            };
            let w = if m == "putn" { bits.min(16) } else { 16 };
            second(&mut f, ops[0], w, names)?;
        }
        "getc" | "pollc" => {
            count(1)?;
            f.op = if m == "getc" { OP_GETC } else { OP_POLLC };
            f.rd = need_register(ops[0])?;
            if width(f.rd) < 8 {
                return Err(format!(
                    "a character needs 8 bits but '{}' has {bits}; read into a0-a5",
                    ops[0]
                ));
            }
        }
        _ => {
            let condition = match m.strip_prefix('b') {
                Some("") => Some("al"),
                Some("cs") => Some("hs"),
                Some("cc") => Some("lo"),
                other => other,
            };
            let code = condition
                .and_then(|c| CONDITIONS.iter().position(|&n| n == c))
                .ok_or_else(|| format!("unknown instruction '{m}'"))?;
            count(1)?;
            f.op = OP_B;
            f.rd = code as u32;
            f.low = target(ops[0])?;
        }
    }
    Ok(f.word())
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

/// Assemble `source` to run on a CPU with `cpu_bits` bits.
pub fn assemble(source: &str, cpu_bits: usize) -> Result<Program, String> {
    assemble_with(source, cpu_bits, &[])
}

/// The width a program asks for, so a suitable CPU can be built for it.
pub fn required_bits(source: &str) -> Result<usize, String> {
    for (index, raw) in source.lines().enumerate() {
        let text = strip_comment(raw);
        if text.is_empty() {
            continue;
        }
        let value = text.strip_prefix(".bits").map(str::trim);
        return value
            .and_then(|v| v.parse().ok())
            .filter(|n| (1..=128).contains(n))
            .ok_or_else(|| {
                format!("line {}: a program must start with .bits N (1 to 128)", index + 1)
            });
    }
    Err("the program is empty; it must start with .bits N".into())
}

fn strip_comment(line: &str) -> String {
    let code = split_outside(line, ';').swap_remove(0);
    match code.find("//") {
        Some(at) if !code[..at].contains(['"', '\'']) => code[..at].trim().to_string(),
        _ => code,
    }
}

/// Like `assemble`, with extra named constants. The constants `bits` (from
/// `.bits`) and `max` (largest number that fits) always exist. `.bits native`
/// means "whatever the CPU has", used by the built-in calculator.
pub fn assemble_with(source: &str, cpu_bits: usize, extra: &[(&str, u128)]) -> Result<Program, String> {
    let bits = match source.lines().map(strip_comment).find(|l| !l.is_empty()) {
        Some(first) if first == ".bits native" => cpu_bits,
        _ => required_bits(source)?,
    };
    if bits > cpu_bits {
        return Err(format!(
            "this program needs a CPU of at least {bits} bits, but this one has {cpu_bits}"
        ));
    }

    let mut names = Names { labels: HashMap::new(), constants: HashMap::new() };
    names.constants.insert("bits".into(), bits as u128);
    names.constants.insert("max".into(), max_value(bits));
    for (name, value) in extra {
        names.constants.insert(name.to_string(), *value);
    }

    let mut program = Program { bits, ram: MIN_RAM, ..Program::default() };
    let mut items: Vec<Item> = Vec::new();
    // data values are worked out at the end, when all labels are known
    let mut data: Vec<(usize, Option<String>)> = Vec::new();
    let mut in_data = false;
    let mut seen_bits = false;

    for (index, raw) in source.lines().enumerate() {
        let line = index + 1;
        let fail = |e: String| format!("line {line}: {e}");
        let code = strip_comment(raw);
        let mut text = code.as_str();
        while let Some(colon) = text.find(':') {
            let name = text[..colon].trim();
            if !is_name(name) {
                break;
            }
            let here = if in_data { data.len() } else { items.len() } as u128;
            if register(name).is_some() || names.constants.contains_key(name) {
                return Err(fail(format!("'{name}' is already a register or constant")));
            }
            if names.labels.insert(name.to_string(), here).is_some() {
                return Err(fail(format!("label '{name}' is defined twice")));
            }
            text = text[colon + 1..].trim();
        }
        if text.is_empty() {
            continue;
        }
        let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let mnemonic = word.to_lowercase();
        let rest = rest.trim();
        let operands: Vec<String> = if rest.is_empty() { Vec::new() } else { split_outside(rest, ',') };

        if mnemonic.starts_with('.') {
            match mnemonic.as_str() {
                ".bits" if !seen_bits => seen_bits = true,
                ".bits" => return Err(fail(".bits appears twice".into())),
                ".raw" => program.raw = true,
                ".ram" => {
                    program.ram = parse_size(rest)
                        .ok_or_else(|| fail("use .ram SIZE, like .ram 8K or .ram 2M".into()))?;
                }
                ".data" => in_data = true,
                ".text" => in_data = false,
                ".equ" => {
                    if operands.len() != 2 || !is_name(&operands[0]) {
                        return Err(fail("use .equ name, value".into()));
                    }
                    let value = evaluate(&operands[1], &names).and_then(Value::plain).map_err(fail)?;
                    if names.constants.insert(operands[0].clone(), value).is_some() {
                        return Err(fail(format!("'{}' is defined twice", operands[0])));
                    }
                }
                ".word" | ".byte" | ".ascii" | ".asciz" | ".space" if !in_data => {
                    return Err(fail(format!("{mnemonic} belongs after .data")));
                }
                ".word" | ".byte" => {
                    data.extend(operands.into_iter().map(|o| (line, Some(o))));
                }
                ".ascii" | ".asciz" => {
                    let inner = rest
                        .strip_prefix('"')
                        .and_then(|t| t.strip_suffix('"'))
                        .ok_or_else(|| fail("expected a \"quoted string\"".into()))?;
                    let mut bytes = unescape(inner).map_err(fail)?;
                    if mnemonic == ".asciz" {
                        bytes.push(0);
                    }
                    data.extend(bytes.iter().map(|b| (line, Some(b.to_string()))));
                }
                ".space" => {
                    let n = evaluate(rest, &names).and_then(Value::plain).map_err(fail)?;
                    if n > DATA_WORDS as u128 {
                        return Err(fail(format!("data memory is limited to {DATA_WORDS} words here")));
                    }
                    data.extend((0..n).map(|_| (line, None)));
                }
                _ => return Err(fail(format!("unknown directive '{mnemonic}'"))),
            }
            continue;
        }
        if in_data {
            return Err(fail("instructions go before .data (or after .text)".into()));
        }
        for (mnemonic, operands) in expand(&mnemonic, operands, &names, bits).map_err(fail)? {
            items.push(Item { line, mnemonic, operands });
        }
    }

    if items.len() > PROGRAM_WORDS {
        return Err(format!(
            "program has {} instructions but memory holds {PROGRAM_WORDS}",
            items.len()
        ));
    }
    if data.len() > DATA_WORDS {
        return Err(format!("data memory is limited to {DATA_WORDS} words here"));
    }

    for (line, expr) in data {
        let value = match expr {
            None => 0,
            Some(expr) => evaluate(&expr, &names)
                .and_then(|v| v.fit(bits.max(ADDR_BITS)))
                .map_err(|e| format!("line {line}: {e}"))?,
        };
        program.data.push(value);
    }
    for item in &items {
        let word = encode(item, &names, bits).map_err(|e| format!("line {}: {e}", item.line))?;
        program.words.push(word);
        let text = format!("{} {}", item.mnemonic, item.operands.join(", "));
        program.lines.push((item.line, text.trim().to_string()));
    }
    Ok(program)
}