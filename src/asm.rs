//! A small assembler. Turns assembly text into 16-bit instruction words.
//!
//! Instruction word:  [15:11] opcode  [10:8] rd  [7:5] rs  [7:0] immediate/address

use std::collections::HashMap;

pub const OP_LDI: u16 = 0; // rd = imm
pub const OP_MOV: u16 = 1; // rd = rs
pub const OP_ADD: u16 = 2; // rd = rd + rs
pub const OP_ADC: u16 = 3; // rd = rd + rs + carry
pub const OP_SUB: u16 = 4; // rd = rd - rs
pub const OP_SBC: u16 = 5; // rd = rd - rs - borrow
pub const OP_CMP: u16 = 6; // flags of rd - rs
pub const OP_AND: u16 = 7;
pub const OP_OR: u16 = 8;
pub const OP_XOR: u16 = 9;
pub const OP_NOT: u16 = 10; // rd = !rd
pub const OP_SHR: u16 = 11; // rd = rd >> 1, carry = bit shifted out
pub const OP_ADDI: u16 = 12; // rd = rd + imm
pub const OP_SUBI: u16 = 13; // rd = rd - imm
pub const OP_CMPI: u16 = 14; // flags of rd - imm
pub const OP_LD: u16 = 15; // rd = ram[X + imm]
pub const OP_ST: u16 = 16; // ram[X + imm] = rd
pub const OP_IN: u16 = 17; // rd = input port
pub const OP_OUT: u16 = 18; // send rd to the output
pub const OP_JMP: u16 = 19;
pub const OP_JZ: u16 = 20;
pub const OP_JNZ: u16 = 21;
pub const OP_JC: u16 = 22;
pub const OP_JNC: u16 = 23;
pub const OP_JA: u16 = 24; // unsigned above: no carry and not zero
pub const OP_JBE: u16 = 25; // unsigned below or equal: carry or zero
pub const OP_HLT: u16 = 26;
pub const OP_LDX: u16 = 27; // X = imm
pub const OP_ADDX: u16 = 28; // X = X + imm (wraps at 256)
pub const OP_CMPX: u16 = 29; // Z = (X == imm); carry untouched
pub const OP_LDY: u16 = 30; // Y = imm
pub const OP_DJNZ: u16 = 31; // Y = Y - 1; jump if Y is not zero

pub const PC_BITS: usize = 8;
pub const PROGRAM_WORDS: usize = 1 << PC_BITS;
pub const HLT_WORD: u16 = OP_HLT << 11;

/// Largest number that fits in `bits` bits.
pub fn max_value(bits: usize) -> u128 {
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Bare,  // hlt
    Rd,    // not r1
    RdRs,  // add r1, r2
    RdImm, // ldi r1, 5
    Imm8,  // ldx 3
    Port,  // in r1, 0   or   in r1, [x+2]
    Load,  // ld r1, [x+4]
    Store, // st [x+4], r1
    Jump,  // jmp label
}

const TABLE: &[(&str, u16, Form)] = &[
    ("ldi", OP_LDI, Form::RdImm),
    ("mov", OP_MOV, Form::RdRs),
    ("add", OP_ADD, Form::RdRs),
    ("adc", OP_ADC, Form::RdRs),
    ("sub", OP_SUB, Form::RdRs),
    ("sbc", OP_SBC, Form::RdRs),
    ("cmp", OP_CMP, Form::RdRs),
    ("and", OP_AND, Form::RdRs),
    ("or", OP_OR, Form::RdRs),
    ("xor", OP_XOR, Form::RdRs),
    ("not", OP_NOT, Form::Rd),
    ("shr", OP_SHR, Form::Rd),
    ("addi", OP_ADDI, Form::RdImm),
    ("subi", OP_SUBI, Form::RdImm),
    ("cmpi", OP_CMPI, Form::RdImm),
    ("ld", OP_LD, Form::Load),
    ("st", OP_ST, Form::Store),
    ("in", OP_IN, Form::Port),
    ("out", OP_OUT, Form::Rd),
    ("jmp", OP_JMP, Form::Jump),
    ("jz", OP_JZ, Form::Jump),
    ("jnz", OP_JNZ, Form::Jump),
    ("jc", OP_JC, Form::Jump),
    ("jnc", OP_JNC, Form::Jump),
    ("ja", OP_JA, Form::Jump),
    ("jbe", OP_JBE, Form::Jump),
    ("hlt", OP_HLT, Form::Bare),
    ("ldx", OP_LDX, Form::Imm8),
    ("addx", OP_ADDX, Form::Imm8),
    ("cmpx", OP_CMPX, Form::Imm8),
    ("ldy", OP_LDY, Form::Imm8),
    ("djnz", OP_DJNZ, Form::Jump),
];

/// An assembled program plus the source text of each instruction.
#[derive(Clone, Default)]
pub struct Program {
    pub words: Vec<u16>,
    /// `lines[address]` is (source line number, normalised instruction text).
    pub lines: Vec<(usize, String)>,
}

struct Item {
    line: usize,
    mnemonic: String,
    operands: Vec<String>,
}

struct Names {
    labels: HashMap<String, u16>,
    constants: HashMap<String, u128>,
}

/// Shorthand instructions that become one real instruction.
fn expand(mnemonic: &str, ops: Vec<String>) -> (String, Vec<String>) {
    let one = |m: &str, a: &[&str]| (m.to_string(), a.iter().map(|s| s.to_string()).collect());
    match (mnemonic, ops.as_slice()) {
        ("nop", []) => one("mov", &["r0", "r0"]),
        ("shl", [r]) => one("add", &[r, r]),
        ("inc", [r]) => one("addi", &[r, "1"]),
        ("dec", [r]) => one("subi", &[r, "1"]),
        ("clr", [r]) => one("xor", &[r, r]),
        ("tst", [r]) => one("cmpi", &[r, "0"]),
        ("inx", []) => one("addx", &["1"]),
        ("dex", []) => one("addx", &["255"]),
        ("jb", _) => ("jc".into(), ops),
        ("jae", _) => ("jnc".into(), ops),
        ("je", _) => ("jz".into(), ops),
        ("jne", _) => ("jnz".into(), ops),
        _ => (mnemonic.to_string(), ops),
    }
}

fn register(token: &str) -> Result<u16, String> {
    token
        .strip_prefix('r')
        .and_then(|n| n.parse::<u16>().ok())
        .filter(|&n| n < 8)
        .ok_or_else(|| format!("'{token}' is not a register (r0 to r7)"))
}

fn atom(token: &str, names: &Names) -> Result<u128, String> {
    if let Some(&address) = names.labels.get(token) {
        return Ok(address as u128);
    }
    if let Some(&value) = names.constants.get(token) {
        return Ok(value);
    }
    let parsed = if let Some(hex) = token.strip_prefix("0x") {
        u128::from_str_radix(hex, 16)
    } else if let Some(bin) = token.strip_prefix("0b") {
        u128::from_str_radix(bin, 2)
    } else {
        token.parse()
    };
    parsed.map_err(|_| format!("'{token}' is not a number or a known label"))
}

/// Evaluate things like `limbs*2+1`: numbers, labels and constants joined by
/// `+`, `-` and `*` (multiplication first).
fn evaluate(expr: &str, names: &Names) -> Result<u128, String> {
    let expr: String = expr.chars().filter(|c| !c.is_whitespace()).collect();
    if expr.is_empty() {
        return Err("a value is missing".into());
    }
    let bytes = expr.as_bytes();
    let mut total: i128 = 0;
    let mut sign: i128 = 1;
    let mut start = 0;
    for i in 0..=bytes.len() {
        let at_operator = i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') && i > start;
        if i == bytes.len() || at_operator {
            let mut product: u128 = 1;
            for factor in expr[start..i].split('*') {
                product = product
                    .checked_mul(atom(factor, names)?)
                    .ok_or("number too big")?;
            }
            total += sign * product as i128;
            if i < bytes.len() {
                sign = if bytes[i] == b'+' { 1 } else { -1 };
                start = i + 1;
            }
        }
    }
    u128::try_from(total).map_err(|_| format!("'{expr}' is negative"))
}

/// Parse `[x]` or `[x+expr]` into the offset.
fn offset(token: &str, names: &Names) -> Result<u128, String> {
    let inner: String = token
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .ok_or_else(|| format!("expected something like [x] or [x+4], got '{token}'"))?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let rest = inner
        .strip_prefix('x')
        .ok_or_else(|| format!("memory is addressed through the x register: [x+offset], got '{token}'"))?;
    if rest.is_empty() {
        Ok(0)
    } else if let Some(expr) = rest.strip_prefix('+') {
        evaluate(expr, names)
    } else {
        Err(format!("expected [x] or [x+offset], got '{token}'"))
    }
}

fn limit(value: u128, max: u128, what: &str) -> Result<u16, String> {
    if value > max {
        Err(format!("{what} {value} is too big (limit {max})"))
    } else {
        Ok(value as u16)
    }
}

fn encode(item: &Item, names: &Names, bits: usize) -> Result<u16, String> {
    let &(_, op, form) = TABLE
        .iter()
        .find(|entry| entry.0 == item.mnemonic)
        .ok_or_else(|| format!("unknown instruction '{}'", item.mnemonic))?;
    let ops = &item.operands;
    let expected = match form {
        Form::Bare => 0,
        Form::Rd | Form::Jump | Form::Imm8 => 1,
        _ => 2,
    };
    if ops.len() != expected {
        return Err(format!("'{}' needs {expected} operand(s), found {}", item.mnemonic, ops.len()));
    }
    let max = max_value(bits);
    let op = op << 11;
    Ok(match form {
        Form::Bare => op,
        Form::Rd => op | register(&ops[0])? << 8,
        Form::RdRs => op | register(&ops[0])? << 8 | register(&ops[1])? << 5,
        Form::Load => {
            op | register(&ops[0])? << 8 | limit(offset(&ops[1], names)?, 255, "offset")?
        }
        Form::Store => {
            op | register(&ops[1])? << 8 | limit(offset(&ops[0], names)?, 255, "offset")?
        }
        Form::RdImm => {
            let value = evaluate(&ops[1], names)?;
            if value > 255 {
                return Err(format!("{value} is too big: an immediate is 0 to 255"));
            }
            if value > max {
                return Err(format!("{value} does not fit in {bits} bits (max {max})"));
            }
            op | register(&ops[0])? << 8 | value as u16
        }
        Form::Imm8 => op | limit(evaluate(&ops[0], names)?, 255, "value")?,
        Form::Port => {
            let rd = register(&ops[0])? << 8;
            if ops[1].starts_with('[') {
                // port number = X + offset
                op | rd | 0x80 | limit(offset(&ops[1], names)?, 127, "port offset")?
            } else {
                op | rd | limit(evaluate(&ops[1], names)?, 127, "port number")?
            }
        }
        Form::Jump => {
            let target = evaluate(&ops[0], names)?;
            if target as usize >= PROGRAM_WORDS {
                return Err(format!("address {target} is outside program memory"));
            }
            op | target as u16
        }
    })
}

/// Assemble `source` for a CPU with the given data width.
pub fn assemble(source: &str, bits: usize) -> Result<Program, String> {
    assemble_with(source, bits, &[])
}

/// Like `assemble`, with extra named constants available as numbers.
/// The constants `bits` and `max` (largest number that fits) always exist.
pub fn assemble_with(source: &str, bits: usize, extra: &[(&str, u128)]) -> Result<Program, String> {
    let mut items: Vec<Item> = Vec::new();
    let mut names = Names { labels: HashMap::new(), constants: HashMap::new() };
    names.constants.insert("bits".into(), bits as u128);
    names.constants.insert("max".into(), max_value(bits));
    for (name, value) in extra {
        names.constants.insert(name.to_string(), *value);
    }

    for (index, raw) in source.lines().enumerate() {
        let line = index + 1;
        let lowered = raw.split(';').next().unwrap().to_lowercase();
        let mut text = lowered.trim();
        while let Some(colon) = text.find(':') {
            let name = text[..colon].trim();
            let valid = !name.is_empty()
                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit());
            if !valid {
                return Err(format!("line {line}: '{name}' is not a valid label name"));
            }
            if names.labels.insert(name.to_string(), items.len() as u16).is_some() {
                return Err(format!("line {line}: label '{name}' is defined twice"));
            }
            text = text[colon + 1..].trim();
        }
        if text.is_empty() {
            continue;
        }
        let (mnemonic, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let operands: Vec<String> = if rest.trim().is_empty() {
            Vec::new()
        } else {
            rest.split(',').map(|s| s.trim().to_string()).collect()
        };
        let (mnemonic, operands) = expand(mnemonic, operands);
        items.push(Item { line, mnemonic, operands });
    }

    if items.len() > PROGRAM_WORDS {
        return Err(format!(
            "program has {} instructions but memory holds {PROGRAM_WORDS}",
            items.len()
        ));
    }

    let mut program = Program::default();
    for item in &items {
        let word = encode(item, &names, bits).map_err(|e| format!("line {}: {e}", item.line))?;
        program.words.push(word);
        let text = if item.operands.is_empty() {
            item.mnemonic.clone()
        } else {
            format!("{} {}", item.mnemonic, item.operands.join(", "))
        };
        program.lines.push((item.line, text));
    }
    Ok(program)
}
