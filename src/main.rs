mod asm;
mod calc;
mod cpu;
mod gates;
mod sim;

use asm::{assemble, Program};
use cpu::{Cpu, Run, MAX_BITS};
use std::io::{self, BufRead, Write};

const DEFAULT_LIMIT: u32 = 20_000;

const HELP: &str = "\
Type a sum like 5+5, 58-19, 12*34 or 7/3 to use the built-in calculator. The
numbers can be bigger than the CPU's width: they are split into chunks.
Or write your own programs:

  load FILE      assemble a file and put it in program memory
  asm            type a program here, finish with a line saying: end
  run            run the program in memory
  in A B C ...   set input ports 0, 1, 2 ... (read by the `in` instruction)
  trace on|off   print every instruction as it runs
  limit N        stop a run after N cycles (now and for later runs)
  list           show the program in memory
  help, quit";

struct Machine {
    cpu: Cpu,
    program: Program,
    calculator_loaded: bool,
    inputs: Vec<u128>,
    trace: bool,
    limit: u32,
}

impl Machine {
    fn new(bits: usize) -> Self {
        let mut cpu = Cpu::new(bits);
        cpu.load(&[]);
        Machine {
            cpu,
            program: Program::default(),
            calculator_loaded: false,
            inputs: Vec::new(),
            trace: false,
            limit: DEFAULT_LIMIT,
        }
    }

    fn max(&self) -> u128 {
        asm::max_value(self.cpu.bits)
    }

    fn install(&mut self, program: Program) {
        self.cpu.load(&program.words);
        println!("loaded {} instructions", program.words.len());
        self.program = program;
        self.calculator_loaded = false;
    }

    fn load_file(&mut self, path: &str) {
        match std::fs::read_to_string(path) {
            Ok(text) => self.assemble_text(&text),
            Err(e) => println!("cannot read {path}: {e}"),
        }
    }

    fn assemble_text(&mut self, text: &str) {
        match assemble(text, self.cpu.bits) {
            Ok(program) => self.install(program),
            Err(message) => println!("{message}"),
        }
    }

    fn set_inputs(&mut self, text: &str) -> Result<(), String> {
        let values: Vec<&str> = text.split([' ', ',']).filter(|s| !s.is_empty()).collect();
        if values.len() > self.cpu.port_count() {
            return Err(format!("there are only {} input ports", self.cpu.port_count()));
        }
        let mut inputs = Vec::new();
        for value in values {
            inputs.push(
                value
                    .parse::<u128>()
                    .ok()
                    .filter(|&n| n <= self.max())
                    .ok_or(format!(
                        "'{value}' is not a whole number from 0 to {} ({}-bit)",
                        self.max(),
                        self.cpu.bits
                    ))?,
            );
        }
        self.inputs = inputs;
        Ok(())
    }

    fn calculate(&mut self, line: &str) {
        let (a, b, operation) = match calc::parse(line, self.cpu.bits) {
            Ok(parsed) => parsed,
            Err(message) => return println!("{message}"),
        };
        if !self.calculator_loaded {
            println!("(loading the built-in calculator program)");
        }
        let answer = calc::calculate(&mut self.cpu, a, b, operation);
        self.program = answer.program;
        self.calculator_loaded = true;
        println!("= {}", answer.text);
        let note = if answer.chunks > 1 {
            format!("{} chunks of {} bits, ", answer.chunks, self.cpu.bits)
        } else {
            String::new()
        };
        println!(
            "  ({note}{} clock cycles, {} wire transitions)",
            answer.cycles, answer.switch_events
        );
    }

    fn run(&mut self) {
        let trace = self.trace;
        let program = &self.program;
        let run = self.cpu.run(&self.inputs, self.limit, |cpu| {
            if trace {
                print_trace(cpu, program);
            }
        });
        for value in &run.outputs {
            println!("out: {value}");
        }
        print_summary(&run, self.limit);
    }
}

fn print_trace(cpu: &Cpu, program: &Program) {
    let pc = cpu.pc() as usize;
    let text = program.lines.get(pc).map_or("hlt (unused memory)", |l| l.1.as_str());
    let regs: Vec<String> = cpu
        .registers()
        .iter()
        .enumerate()
        .map(|(i, v)| format!("r{i}={v}"))
        .collect();
    println!(
        "  {pc:>3}  {text:<18} {}  X={} Y={} Z={} C={}",
        regs.join(" "),
        cpu.index_x(),
        cpu.index_y(),
        cpu.zero() as u8,
        cpu.carry() as u8
    );
}

fn print_summary(run: &Run, limit: u32) {
    if run.halted {
        println!("halted after {} cycles ({} wire transitions)", run.cycles, run.switch_events);
    } else {
        println!("stopped after {limit} cycles without halting (infinite loop? raise it with `limit`)");
    }
    let regs: Vec<String> = run.registers.iter().enumerate().map(|(i, v)| format!("r{i}={v}")).collect();
    println!("{}  Z={} C={}", regs.join(" "), run.zero as u8, run.carry as u8);
}

/// Print every single transistor in the machine.
fn dump_netlist(cpu: &Cpu) -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(out, "# node 0 = VDD, node 1 = GND")?;
    writeln!(out, "# id  type  gate  channel_a  channel_b")?;
    for (id, t) in cpu.circuit.transistors.iter().enumerate() {
        writeln!(out, "{id} {:?} {} {} {}", t.kind, t.gate, t.a, t.b)?;
    }
    out.flush()
}

fn parse_bits(text: &str) -> Option<usize> {
    text.trim().parse().ok().filter(|n| (1..=MAX_BITS).contains(n))
}

/// Ask at startup. Pressing Enter picks the maximum.
fn ask_bits() -> Option<usize> {
    loop {
        print!("How many bits? (1-{MAX_BITS}, Enter for {MAX_BITS}) ");
        io::stdout().flush().ok();
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).unwrap_or(0) == 0 {
            return None;
        }
        if line.trim().is_empty() {
            return Some(MAX_BITS);
        }
        match parse_bits(&line) {
            Some(bits) => return Some(bits),
            None => println!("Please enter a number from 1 to {MAX_BITS}."),
        }
    }
}

/// Remove `--name value` from the arguments and return the value.
fn take_option(args: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    match args.iter().position(|a| a == name) {
        None => Ok(None),
        Some(at) => {
            let value = args.get(at + 1).cloned().ok_or(format!("{name} needs a value"))?;
            args.drain(at..at + 2);
            Ok(Some(value))
        }
    }
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    let found = args.iter().any(|a| a == name);
    args.retain(|a| a != name);
    found
}

fn repl(machine: &mut Machine) {
    let stdin = io::stdin();
    loop {
        print!("> ");
        io::stdout().flush().ok();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let line = line.trim();
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match command {
            "" => {}
            "quit" | "exit" => break,
            "help" | "?" => println!("{HELP}"),
            "load" => machine.load_file(rest),
            "run" => machine.run(),
            "in" => {
                if let Err(message) = machine.set_inputs(rest) {
                    println!("{message}");
                }
            }
            "trace" => machine.trace = rest != "off",
            "limit" => match rest.parse() {
                Ok(n) => machine.limit = n,
                Err(_) => println!("limit needs a number"),
            },
            "list" => {
                for (address, (word, (_, text))) in
                    machine.program.words.iter().zip(&machine.program.lines).enumerate()
                {
                    println!("{address:>3}  {word:016b}  {text}");
                }
            }
            "asm" => {
                let mut text = String::new();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    if line.trim() == "end" {
                        break;
                    }
                    text.push_str(&line);
                    text.push('\n');
                }
                machine.assemble_text(&text);
            }
            _ if calc::looks_like_sum(line) => machine.calculate(line),
            _ => println!("unknown command '{command}' (type help)"),
        }
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |message: String| -> ! {
        eprintln!("{message}");
        std::process::exit(1)
    };

    let bits = match take_option(&mut args, "--bits") {
        Ok(None) => None,
        Ok(Some(text)) => Some(parse_bits(&text).unwrap_or_else(|| fail(format!("--bits needs a number from 1 to {MAX_BITS}")))),
        Err(message) => fail(message),
    };
    let inputs = take_option(&mut args, "--in").unwrap_or_else(|m| fail(m));
    let limit = take_option(&mut args, "--limit").unwrap_or_else(|m| fail(m));
    let trace = take_flag(&mut args, "--trace");
    let netlist = take_flag(&mut args, "--netlist");

    let configure = |machine: &mut Machine| {
        machine.trace = trace;
        if let Some(text) = &limit {
            machine.limit = text.parse().unwrap_or_else(|_| fail("--limit needs a number".into()));
        }
        if let Some(text) = &inputs {
            machine.set_inputs(text).unwrap_or_else(|m| fail(m));
        }
    };

    if netlist {
        // ignore a closed pipe (e.g. `--netlist | head`)
        let _ = dump_netlist(&Cpu::new(bits.unwrap_or(MAX_BITS)));
        return;
    }

    if args.len() == 1 && args[0].ends_with(".asm") {
        let mut machine = Machine::new(bits.unwrap_or(MAX_BITS));
        configure(&mut machine);
        let text = std::fs::read_to_string(&args[0]).unwrap_or_else(|e| fail(format!("cannot read {}: {e}", args[0])));
        match assemble(&text, machine.cpu.bits) {
            Ok(program) => machine.install(program),
            Err(message) => fail(message),
        }
        machine.run();
        return;
    }
    if !args.is_empty() {
        let mut machine = Machine::new(bits.unwrap_or(MAX_BITS));
        machine.calculate(&args.join(" "));
        return;
    }

    let Some(bits) = bits.or_else(ask_bits) else {
        return;
    };
    let mut machine = Machine::new(bits);
    configure(&mut machine);
    println!(
        "{bits}-bit transistor-level CPU: {} transistors, {} wires",
        machine.cpu.circuit.transistors.len(),
        machine.cpu.circuit.node_count()
    );
    println!(
        "Registers hold 0 to {}. Type a sum (any size up to {} bits), or help.",
        machine.max(),
        calc::max_operand_bits(bits)
    );
    repl(&mut machine);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asm::PROGRAM_WORDS;

    fn run_source(bits: usize, source: &str, inputs: &[u128]) -> Run {
        let program = assemble(source, bits).unwrap();
        let mut cpu = Cpu::new(bits);
        cpu.load(&program.words);
        cpu.run(inputs, 100_000, |_| {})
    }

    #[test]
    fn fibonacci() {
        let run = run_source(8, include_str!("../programs/fibonacci.asm"), &[]);
        assert!(run.halted);
        assert_eq!(run.outputs, [0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 233]);
        let run = run_source(4, include_str!("../programs/fibonacci.asm"), &[]);
        assert_eq!(run.outputs, [0, 1, 1, 2, 3, 5, 8, 13]);
        let run = run_source(128, include_str!("../programs/fibonacci.asm"), &[]);
        let mut expected = vec![0u128, 1];
        while let Some(next) = expected[expected.len() - 1].checked_add(expected[expected.len() - 2]) {
            expected.push(next);
        }
        assert_eq!(run.outputs, expected, "every Fibonacci number below 2^128");
    }

    #[test]
    fn gcd() {
        let src = include_str!("../programs/gcd.asm");
        for (a, b, g) in [(48, 18, 6), (17, 5, 1), (0, 5, 5), (7, 0, 7), (100, 100, 100), (200, 150, 50)] {
            let run = run_source(8, src, &[a, b]);
            assert_eq!(run.outputs, [g], "gcd({a}, {b})");
        }
    }

    #[test]
    fn primes() {
        let run = run_source(8, include_str!("../programs/primes.asm"), &[30]);
        assert!(run.halted);
        assert_eq!(run.outputs, [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]);
    }

    #[test]
    fn memory() {
        let run = run_source(8, include_str!("../programs/memory_sum.asm"), &[]);
        assert_eq!(run.outputs, [55]);
    }

    /// Every ALU instruction, checked against the same operation done in Rust.
    #[test]
    fn instruction_set() {
        let src = "
            in r1, 0
            in r2, 1
            mov r3, r1
            and r3, r2
            out r3
            mov r3, r1
            or r3, r2
            out r3
            mov r3, r1
            xor r3, r2
            out r3
            mov r3, r1
            not r3
            out r3
            mov r3, r1
            shr r3
            out r3
            ldi r4, 0
            adc r4, r4      ; carry from shr
            out r4
            mov r3, r1
            addi r3, 3
            out r3
            mov r3, r1
            subi r3, 3
            out r3
            ldi r5, 0
            cmp r1, r2
            jc less
            jz equal
            ldi r5, 3       ; above
            jmp end
        less:
            ldi r5, 1
            jmp end
        equal:
            ldi r5, 2
        end:
            out r5
            hlt";
        let max = 255u128;
        for (a, b) in [(0, 0), (1, 2), (200, 100), (100, 200), (255, 255), (170, 85), (3, 250)] {
            let run = run_source(8, src, &[a, b]);
            let expected = [
                a & b,
                a | b,
                a ^ b,
                !a & max,
                a >> 1,
                a & 1,
                (a + 3) & max,
                a.wrapping_sub(3) & max,
                if a < b { 1 } else if a == b { 2 } else { 3 },
            ];
            assert_eq!(run.outputs, expected, "a={a} b={b}");
        }
    }

    /// Conditional jumps ja / jbe pick the right way.
    #[test]
    fn unsigned_jumps() {
        let src = "
            in r1, 0
            in r2, 1
            cmp r1, r2
            ldi r3, 0
            ja above
            jmp after_a
        above: ldi r3, 1
        after_a:
            out r3
            cmp r1, r2
            ldi r3, 0
            jbe below_eq
            jmp after_b
        below_eq: ldi r3, 1
        after_b:
            out r3
            hlt";
        for (a, b) in [(5, 3), (3, 5), (4, 4), (0, 255), (255, 0)] {
            let run = run_source(8, src, &[a, b]);
            assert_eq!(run.outputs, [(a > b) as u128, (a <= b) as u128], "{a} vs {b}");
        }
    }

    /// X and Y: indexed memory, indexed ports, djnz, and cmpx leaving carry alone.
    #[test]
    fn index_registers() {
        let src = "
            ldx 0
        copy:                   ; ports 0..3 -> memory 10..13
            in  r1, [x+0]
            st  [x+10], r1
            addx 1
            cmpx 4
            jnz copy
            ldy 4
            ldx 3
        back:                   ; print them in reverse with djnz
            ld  r1, [x+10]
            out r1
            dex
            djnz back
            ; carry survives addx / cmpx / djnz
            ldi r1, 255
            addi r1, 1          ; carry = 1
            ldx 0
            addx 7
            cmpx 7
            ldy 2
            djnz keep
        keep:
            ldi r2, 0
            adc r2, r0          ; r2 = carry (r0 is 0 after reset)
            out r2
            ; ram wraps with X: 255 + 3 = address 2
            ldx 255
            ldi r3, 77
            st  [x+3], r3
            ldx 0
            ld  r4, [x+2]
            out r4
            hlt";
        let run = run_source(8, src, &[11, 22, 33, 44]);
        assert_eq!(run.outputs, [44, 33, 22, 11, 1, 77]);
        assert!(run.halted);
    }

    /// Data memory keeps values apart, and reset wipes it between runs.
    #[test]
    fn memory_isolation_and_reset() {
        let bits = 8;
        let store_it = assemble("ldi r2, 99\nldx 7\nst [x], r2\nldx 6\nld r4, [x]\nout r4\nld r4, [x+1]\nout r4\nhlt", bits).unwrap();
        let read_only = assemble("ldx 7\nld r4, [x]\nout r4\nhlt", bits).unwrap();
        let mut cpu = Cpu::new(bits);
        cpu.load(&store_it.words);
        assert_eq!(cpu.run(&[], 1000, |_| {}).outputs, [0, 99]);
        cpu.load(&read_only.words);
        assert_eq!(cpu.run(&[], 1000, |_| {}).outputs, [0], "reset should clear RAM");
    }

    /// 1 and 2 bit CPUs are tiny but they still run programs.
    #[test]
    fn tiny_widths() {
        let run = run_source(1, "in r1, 0\nin r2, 1\nadd r1, r2\nout r1\nhlt", &[1, 1]);
        assert_eq!(run.outputs, [0]);
        assert!(run.carry);
        let run = run_source(2, "ldi r1, 3\nldx 1\nst [x], r1\nld r3, [x]\nout r3\nhlt", &[]);
        assert_eq!(run.outputs, [3]);
    }

    /// The widest CPU: full 128-bit registers.
    #[test]
    fn full_width() {
        let run = run_source(128, "in r1, 0\nin r2, 1\nadd r1, r2\nout r1\nldi r3, 0\nadc r3, r0\nout r3\nhlt", &[u128::MAX, 2]);
        assert_eq!(run.outputs, [1, 1]);
    }

    #[test]
    fn assembler_errors() {
        let bad = |src: &str, bits: usize| assemble(src, bits).err().unwrap_or_default();
        assert!(bad("foo r1", 8).contains("unknown instruction"));
        assert!(bad("ldi r1, 300", 16).contains("too big"));
        assert!(bad("ldi r1, 16", 4).contains("does not fit in 4 bits"));
        assert!(bad("ldi r9, 1", 8).contains("not a register"));
        assert!(bad("jmp nowhere", 8).contains("nowhere"));
        assert!(bad("a:\na:\nhlt", 8).contains("twice"));
        assert!(bad("add r1", 8).contains("needs 2"));
        assert!(bad("hlt\nbad op", 8).starts_with("line 2"));
        assert!(bad("ld r1, [r2]", 8).contains("x register"));
        assert!(bad("ldx 300", 8).contains("too big"));
        let long = "nop\n".repeat(PROGRAM_WORDS + 1);
        assert!(bad(&long, 8).contains("instructions"));
        assert!(assemble("ldi r1, max\nldi r2, bits\nldi r3, 0x0f\nldi r4, 0b101\nld r1, [x + 2*3 - 1]\nhlt", 4).is_ok());
    }
}
