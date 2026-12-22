//! The calculator front end. It parses text, splits the numbers into
//! `bits`-wide chunks for the input pins, and turns the output chunks back
//! into digits. The arithmetic itself is the assembly program in
//! `programs/calc.asm` running on the transistor CPU.

use crate::asm::{assemble_with, max_value, Program};
use crate::cpu::{Cpu, Io, MAX_BITS};

pub const SOURCE: &str = include_str!("../programs/calc.asm");

#[derive(Clone, Copy)]
pub enum Operation {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
}

pub struct Answer {
    /// The result as text, e.g. `42`, `-7` or `2 remainder 1`.
    pub text: String,
    /// How many chunks each operand was split into.
    pub chunks: usize,
    pub program: Program,
    pub cycles: u64,
    pub switch_events: u64,
}

/// Biggest operand a CPU of this width can take: 128 bits, or fewer when the
/// CPU is so narrow that its memory could not hold all the chunks.
pub fn max_operand_bits(bits: usize) -> usize {
    MAX_BITS.min(60 * bits)
}

/// Does this look like a sum rather than a command?
pub fn looks_like_sum(input: &str) -> bool {
    input.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// Parse things like `5+5`, `58 - 19`, `6 x 7` or `7 divided by 3`.
pub fn parse(input: &str, bits: usize) -> Result<(u128, u128, Operation), String> {
    let text = input
        .to_lowercase()
        .replace("divided by", "/")
        .replace("multiplied by", "*")
        .replace("times", "*")
        .replace("plus", "+")
        .replace("minus", "-")
        .replace(['x', '×'], "*")
        .replace('÷', "/");

    let at = text
        .find(['+', '-', '*', '/'])
        .ok_or("expected something like 5+5, 58-19, 6*7 or 7/3")?;
    let operation = match text.as_bytes()[at] {
        b'+' => Operation::Add,
        b'-' => Operation::Sub,
        b'*' => Operation::Mul,
        _ => Operation::Div,
    };
    let limit = max_operand_bits(bits);
    let number = |s: &str| {
        let s = s.trim().replace('_', "");
        s.parse::<u128>()
            .ok()
            .filter(|n| bit_length(*n) <= limit)
            .ok_or_else(|| {
                if limit < 128 {
                    format!("'{s}' is not a whole number of at most {limit} bits (the limit for a {bits}-bit CPU)")
                } else {
                    format!("'{s}' is not a whole number from 0 to {}", u128::MAX)
                }
            })
    };
    Ok((number(&text[..at])?, number(&text[at + 1..])?, operation))
}

fn bit_length(n: u128) -> usize {
    128 - n.leading_zeros() as usize
}

/// Chunk `i` (counting from the least significant) of `value`.
fn chunk(value: u128, i: usize, bits: usize) -> u128 {
    match i.checked_mul(bits) {
        Some(shift) if shift < 128 => (value >> shift) & max_value(bits),
        _ => 0,
    }
}

/// Decimal digits of a number stored as little-endian chunks of `bits` bits.
pub fn decimal(chunks: &[u128], bits: usize) -> String {
    let mut digits: Vec<u8> = vec![0]; // little-endian decimal digits
    for value in chunks.iter().rev() {
        for bit in (0..bits).rev() {
            let mut carry = (value >> bit & 1) as u8;
            for digit in digits.iter_mut() {
                let v = *digit * 2 + carry;
                *digit = v % 10;
                carry = v / 10;
            }
            if carry > 0 {
                digits.push(carry);
            }
        }
    }
    digits.iter().rev().map(|d| (b'0' + d) as char).collect()
}

/// Collects the numbers the calculator program prints.
#[derive(Default)]
struct Numbers(Vec<u128>);

impl Io for Numbers {
    fn getc(&mut self, _wait: bool) -> Option<u8> {
        None
    }
    fn putc(&mut self, _byte: u8) {}
    fn putn(&mut self, value: u128) {
        self.0.push(value);
    }
    fn sleep(&mut self, _milliseconds: u16) {}
}

/// Assemble the calculator for just enough chunks, load it into the CPU's
/// program memory, feed it the two numbers and run it.
pub fn calculate(cpu: &mut Cpu, a: u128, b: u128, operation: Operation) -> Answer {
    let bits = cpu.bits;
    let n = bit_length(a | b).div_ceil(bits).max(1);
    let program = assemble_with(SOURCE, bits, &[("limbs", n as u128)]).expect("built-in calculator");
    cpu.load(&program);

    let op = operation as u128;
    let mut ports = vec![0u128; cpu.port_count()];
    for i in 0..n {
        ports[i] = chunk(a, i, bits);
        ports[n + i] = chunk(b, i, bits);
    }
    ports[2 * n] = op & 1;
    ports[2 * n + 1] = op >> 1;

    let mut out = Numbers::default();
    let run = cpu.run(&ports, Some(20_000_000), &mut out, |_| {});
    assert!(run.halted, "calculator program never halted");
    assert_eq!(out.0.len(), 2 * n + 1);
    let flag = out.0[0] != 0;
    let chunks = &out.0[1..];
    let text = match operation {
        Operation::Add => decimal(&chunks[..n + 1], bits),
        Operation::Sub => format!("{}{}", if flag { "-" } else { "" }, decimal(&chunks[..n], bits)),
        Operation::Mul => decimal(chunks, bits),
        Operation::Div if flag => "error: division by zero".into(),
        Operation::Div => format!(
            "{} remainder {}",
            decimal(&chunks[..n], bits),
            decimal(&chunks[n..], bits)
        ),
    };
    Answer { text, chunks: n, program, cycles: run.cycles, switch_events: run.switch_events }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected(a: u128, b: u128, operation: Operation) -> Option<String> {
        match operation {
            Operation::Add => a.checked_add(b).map(|v| v.to_string()),
            Operation::Sub if a >= b => Some((a - b).to_string()),
            Operation::Sub => Some(format!("-{}", b - a)),
            Operation::Mul => a.checked_mul(b).map(|v| v.to_string()),
            Operation::Div if b == 0 => Some("error: division by zero".into()),
            Operation::Div => Some(format!("{} remainder {}", a / b, a % b)),
        }
    }

    fn check(cpu: &mut Cpu, a: u128, b: u128) {
        for operation in [Operation::Add, Operation::Sub, Operation::Mul, Operation::Div] {
            if let Some(want) = expected(a, b, operation) {
                let got = calculate(cpu, a, b, operation).text;
                assert_eq!(got, want, "{}-bit: a={a} b={b} op={}", cpu.bits, operation as u8);
            }
        }
    }

    /// Every possible pair of inputs on the small CPUs, including values
    /// well past the CPU's own width.
    #[test]
    fn exhaustive_small() {
        for bits in [1, 2, 3] {
            let mut cpu = Cpu::new(bits);
            for a in 0..9 {
                for b in 0..9 {
                    check(&mut cpu, a, b);
                }
            }
        }
        let mut cpu = Cpu::new(4);
        for a in [0, 1, 7, 15, 16, 17, 31, 100] {
            for b in [0, 1, 3, 15, 16, 255, 256] {
                check(&mut cpu, a, b);
            }
        }
    }

    fn random_cases(bits: usize, narrow: bool) {
        let mut seed: u64 = 0x2545F4914F6CDD1D ^ bits as u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut cpu = Cpu::new(bits);
        let operand_bits = max_operand_bits(bits).min(if narrow { 14 } else { 128 });
        let mask = max_value(operand_bits);
        let edges: &[u128] = if narrow { &[0, 1, mask, mask / 2 + 1] } else { &[mask] };
        for &a in edges {
            for &b in edges {
                check(&mut cpu, a & mask, b & mask);
            }
        }
        for _ in 0..if narrow { 3 } else { 1 } {
            let a = (random() as u128) << 64 | random() as u128;
            let shift = random() % operand_bits as u64;
            let b = ((random() as u128) << 64 | random() as u128) >> shift;
            check(&mut cpu, a & mask, (b & mask).max(1));
        }
    }

    /// Operands far wider than the CPU, on narrow CPUs (many chunks).
    #[test]
    fn numbers_wider_than_the_cpu() {
        for bits in [1usize, 2, 5, 8, 16] {
            random_cases(bits, true);
        }
    }

    /// Full 128-bit operands on wide CPUs. Slow (minutes), so run on request:
    /// cargo test --release -- --ignored
    #[test]
    #[ignore]
    fn full_size_operands() {
        for bits in [33usize, 64, 128] {
            random_cases(bits, false);
        }
    }

    #[test]
    fn decimal_matches_rust() {
        for value in [0u128, 1, 9, 10, 255, 65536, u64::MAX as u128, u128::MAX] {
            for bits in [1usize, 3, 8, 64, 128] {
                let n = 128usize.div_ceil(bits);
                let chunks: Vec<u128> = (0..n).map(|i| chunk(value, i, bits)).collect();
                assert_eq!(decimal(&chunks, bits), value.to_string());
            }
        }
    }

    #[test]
    fn parsing() {
        for text in ["7/3", "7 divided by 3", " 7 \u{f7} 3 "] {
            let (a, b, op) = parse(text, 8).unwrap();
            assert!(matches!(op, Operation::Div));
            assert_eq!((a, b), (7, 3));
        }
        assert!(parse("hello", 8).is_err());
        assert!(parse("1000+1", 8).is_ok(), "numbers may be wider than the CPU");
        assert!(parse("100000000000000000000000000000000000000000+1", 128).is_err());
        assert!(parse("1000000000000000000000000+1", 1).is_err(), "too many chunks for memory");
    }
}