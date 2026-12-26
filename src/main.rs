mod asm;
mod calc;
mod console;
mod cpu;
mod devices;
mod gates;
mod host;
mod sim;
mod tlang;

use asm::{assemble, register_name, required_bits, Program};
use console::Console;
use cpu::{Cpu, Run, MAX_BITS};
use devices::{max_ram, parse_size, size_text, Disk, MAX_DISK, MIN_DISK, MIN_RAM};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const HELP: &str = "\
Type a sum like 5+5, 58-19, 12*34 or 7/3 to use the built-in calculator. The
numbers can be bigger than the CPU's width: they are split into chunks.
Or write your own programs:

  load FILE      assemble a file and put it in program memory
  asm            type a program here, finish with a line saying: end
  run            run the program in memory
  in A B C ...   set number input ports 0, 1, 2 ... (read by the `in` instruction)
  trace on|off   print every instruction as it runs
  limit N|off    stop a run after N cycles (off by default)
  list           show the program in memory
  help, quit";

struct Machine {
    console: Console,
    cpu: Cpu,
    program: Program,
    calculator_loaded: bool,
    inputs: Vec<u128>,
    trace: bool,
    limit: Option<u64>,
}

impl Machine {
    fn new(bits: usize) -> Self {
        Machine {
            console: Console::new(),
            cpu: Cpu::new(bits),
            program: Program::default(),
            calculator_loaded: false,
            inputs: Vec::new(),
            trace: false,
            limit: None,
        }
    }

    fn max(&self) -> u128 {
        asm::max_value(self.cpu.bits)
    }

    fn install(&mut self, program: Program) {
        if let Err(message) = self.cpu.check(&program) {
            return println!("{message}");
        }
        self.cpu.load(&program);
        eprintln!(
            "loaded {} instructions ({}-bit program on a {}-bit CPU)",
            program.words.len(),
            program.bits,
            self.cpu.bits
        );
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
        self.console.begin(program.raw);
        let run = self.cpu.run(&self.inputs, self.limit, &mut self.console, |cpu| {
            if trace {
                print_trace(cpu, program);
            }
        });
        self.console.end();
        print_summary(&run);
    }
}

fn registers_text(registers: &[u128]) -> String {
    // r0-r7 always; address registers only when they are not zero
    registers
        .iter()
        .enumerate()
        .filter(|&(i, &v)| i < 8 || v != 0)
        .map(|(i, v)| format!("{}={v}", register_name(i as u32)))
        .collect::<Vec<_>>()
        .join(" ")
}

// Trace and summary go to stderr, so a program's own output stays clean.
fn print_trace(cpu: &Cpu, program: &Program) {
    let pc = cpu.pc() as usize;
    let text = program.lines.get(pc).map_or("hlt (unused memory)", |l| l.1.as_str());
    let [n, z, c, v] = cpu.flags().map(|f| f as u8);
    eprintln!("  {pc:>4}  {text:<24} {}  N={n} Z={z} C={c} V={v}", registers_text(&cpu.registers()));
}

fn print_summary(run: &Run) {
    let how = if run.halted { "halted" } else { "stopped without halting" };
    eprintln!("{how} after {} cycles ({} wire transitions)", run.cycles, run.switch_events);
    eprintln!(
        "{}  N={} Z={} C={} V={}",
        registers_text(&run.registers),
        run.negative as u8,
        run.zero as u8,
        run.carry as u8,
        run.overflow as u8
    );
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
/// (Reads stdin directly, before the console thread exists.)
fn ask_bits() -> Option<usize> {
    loop {
        print!("How many bits? (1-{MAX_BITS}, Enter for {MAX_BITS}) ");
        io::stdout().flush().ok();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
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

/// Ask for a size between `min` and `max`; Enter (or end of input) picks
/// `default`.
fn ask_size(question: &str, min: u64, max: u64, default: u64) -> u64 {
    loop {
        print!(
            "{question} ({} to {}, Enter for {}) ",
            size_text(min),
            size_text(max - max % (1 << 20).min(max)),
            size_text(default)
        );
        io::stdout().flush().ok();
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
            return default;
        }
        match parse_size(&line).filter(|n| (min..=max).contains(n)) {
            Some(size) => return size,
            None => println!("Please enter a size in that range, like 8K, 64M or 1G."),
        }
    }
}

/// Open the disk file, or make one if there is none yet.
fn open_disk(path: &Path, size: Option<u64>) -> Result<Disk, String> {
    let fail = |e: io::Error| format!("disk {}: {e}", path.display());
    if path.exists() {
        return Disk::open(path).map_err(fail);
    }
    let size = size.unwrap_or_else(|| {
        println!("No disk file found at {}", path.display());
        ask_size("How much storage should it have?", MIN_DISK, MAX_DISK, 1 << 20)
    });
    Disk::create(path, size).map_err(fail)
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
    loop {
        print!("> ");
        io::stdout().flush().ok();
        let Some(line) = machine.console.read_line() else {
            break;
        };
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
                Ok(n) => machine.limit = Some(n),
                Err(_) if rest == "off" => machine.limit = None,
                Err(_) => println!("limit needs a number or off"),
            },
            "list" => {
                for (address, (word, (_, text))) in
                    machine.program.words.iter().zip(&machine.program.lines).enumerate()
                {
                    println!("{address:>4}  {word:08x}  {text}");
                }
            }
            "asm" => {
                let mut text = String::new();
                while let Some(line) = machine.console.read_line() {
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
    let mut size_option = |name: &str, min: u64, max: u64| {
        take_option(&mut args, name).unwrap_or_else(|m| fail(m)).map(|text| {
            parse_size(&text).filter(|n| (min..=max).contains(n)).unwrap_or_else(|| {
                fail(format!("{name} needs a size from {} to {}", size_text(min), size_text(max)))
            })
        })
    };
    let ram = size_option("--ram", MIN_RAM, max_ram());
    let disk_size = size_option("--disk-size", MIN_DISK, MAX_DISK);
    let disk_path = take_option(&mut args, "--disk")
        .unwrap_or_else(|m| fail(m))
        .map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("disk.img"), PathBuf::from);
    let open = || open_disk(&disk_path, disk_size).unwrap_or_else(|m| fail(m));

    let configure = |machine: &mut Machine| {
        machine.trace = trace;
        if let Some(text) = &limit {
            machine.limit = Some(text.parse().unwrap_or_else(|_| fail("--limit needs a number".into())));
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
        let text = std::fs::read_to_string(&args[0])
            .unwrap_or_else(|e| fail(format!("cannot read {}: {e}", args[0])));
        // without --bits, build the CPU the program asks for
        let bits = bits.unwrap_or_else(|| required_bits(&text).unwrap_or_else(|m| fail(m)));
        let disk = open();
        let mut machine = Machine::new(bits);
        machine.cpu.disk = Some(disk);
        configure(&mut machine);
        match assemble(&text, bits) {
            Ok(program) => {
                // without --ram, install what the program asks for
                let needed = ram.unwrap_or(program.ram.max(MIN_RAM));
                if needed > max_ram() {
                    fail(format!("this program needs more than {} of RAM", size_text(max_ram())));
                }
                machine.cpu.set_ram(needed);
                machine.cpu.check(&program).unwrap_or_else(|m| fail(m));
                machine.install(program);
            }
            Err(message) => fail(message),
        }
        machine.run();
        return;
    }
    if !args.is_empty() {
        let mut machine = Machine::new(bits.unwrap_or(MAX_BITS));
        machine.cpu.set_ram(ram.unwrap_or(MIN_RAM));
        machine.calculate(&args.join(" "));
        return;
    }

    let Some(bits) = bits.or_else(ask_bits) else {
        return;
    };
    let ram = ram.unwrap_or_else(|| ask_size("How much RAM?", MIN_RAM, max_ram(), 64 << 10));
    let disk = open();
    let mut machine = Machine::new(bits);
    machine.cpu.set_ram(ram);
    machine.cpu.disk = Some(disk);
    configure(&mut machine);
    println!("{} of RAM, {} disk", size_text(ram), size_text(machine.cpu.disk.as_ref().unwrap().size()));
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
mod tests;