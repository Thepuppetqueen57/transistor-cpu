use super::*;
use crate::asm::{max_value, PROGRAM_WORDS};
use crate::cpu::Io;
use crate::devices::Disk;
use std::collections::VecDeque;

#[derive(Default)]
struct Test {
    input: VecDeque<u8>,
    text: Vec<u8>,
    numbers: Vec<u128>,
}

impl Io for Test {
    fn getc(&mut self, _wait: bool) -> Option<u8> {
        self.input.pop_front()
    }
    fn putc(&mut self, byte: u8) {
        self.text.push(byte);
    }
    fn putn(&mut self, value: u128) {
        self.numbers.push(value);
    }
    fn sleep(&mut self, _milliseconds: u16) {}
}

fn run_on(cpu: &mut Cpu, source: &str, inputs: &[u128], typed: &str) -> (Run, Test) {
    let program = assemble(source, cpu.bits).unwrap();
    cpu.load(&program);
    let mut io = Test { input: typed.bytes().collect(), ..Test::default() };
    let run = cpu.run(inputs, Some(100_000), &mut io, |_| {});
    assert!(run.halted, "did not halt");
    (run, io)
}

fn numbers(cpu: &mut Cpu, source: &str, inputs: &[u128]) -> Vec<u128> {
    run_on(cpu, source, inputs, "").1.numbers
}

#[test]
fn example_programs() {
    let mut cpu = Cpu::new(8);
    assert_eq!(numbers(&mut cpu, include_str!("../programs/fibonacci.asm"), &[]), [0, 1, 1, 2, 3, 5, 8, 13]);
    assert_eq!(numbers(&mut cpu, include_str!("../programs/memory_sum.asm"), &[]), [55]);
    for (a, b, g) in [(48, 18, 6), (17, 5, 1), (0, 5, 5), (7, 0, 7), (200, 150, 50)] {
        assert_eq!(numbers(&mut cpu, include_str!("../programs/gcd.asm"), &[a, b]), [g]);
    }
    assert_eq!(
        numbers(&mut cpu, include_str!("../programs/primes.asm"), &[30]),
        [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]
    );
    let (_, io) = run_on(&mut cpu, include_str!("../programs/rot13.asm"), &[], "Hello, World!");
    assert_eq!(io.text, b"Uryyb, Jbeyq!");
    let (_, io) = run_on(&mut cpu, include_str!("../programs/keys.asm"), &[], "dsq");
    assert!(io.text.ends_with(b"\x1b[22;1H"));
    assert!(String::from_utf8_lossy(&io.text).contains("\x1b[6;11H@"));
}

#[test]
fn guessing_game() {
    let mut cpu = Cpu::new(8);
    // the first Enter is seen at once, so the secret is 1
    let (_, io) = run_on(&mut cpu, include_str!("../programs/guess.asm"), &[], "\n50\n1\n");
    let text = String::from_utf8(io.text).unwrap();
    assert!(text.ends_with("Your guess? Too high.\nYour guess? Correct!\n"), "{text}");
}

#[test]
fn text_io_on_a_one_bit_cpu() {
    let mut cpu = Cpu::new(1);
    let (_, io) = run_on(&mut cpu, include_str!("../programs/hello.asm"), &[], "Ada\n");
    assert_eq!(io.text, b"What is your name? Hello, Ada!\n");
}

#[test]
fn width_rule() {
    let src = ".bits 4\n hlt";
    for bits in [1, 2, 3] {
        assert!(assemble(src, bits).err().unwrap().contains("at least 4 bits"));
    }
    for bits in [4, 5, 64, 128] {
        assert!(assemble(src, bits).is_ok());
    }
    assert!(assemble("hlt", 8).err().unwrap().contains(".bits"));
    assert!(assemble("mov r0, #1\n.bits 4", 8).is_err(), ".bits must come first");
}

/// Every data instruction and every condition, compared with Rust, for a
/// program of one width running on CPUs of that width and wider.
#[test]
fn same_results_on_every_wider_cpu() {
    const OPS: [&str; 12] = ["adds", "adcs", "subs", "sbcs", "rsbs", "ands", "orrs", "eors", "bics", "lsls", "lsrs", "asrs"];
    const CONDITIONS: [&str; 14] = ["eq", "ne", "hs", "lo", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le"];
    for (width, cpus) in [(4usize, [4usize, 8, 33]), (8, [8, 16, 128]), (20, [20, 32, 64])] {
        let mut body = String::new();
        for op in OPS {
            // start every operation from C = 1
            body += &format!("cmp r0, r0\n {op} r3, r1, r2\n putn r3\n bl flags\n");
        }
        body += "cmp r1, r2\n";
        for (i, c) in CONDITIONS.iter().enumerate() {
            body += &format!("b{c} yes{i}\n putn #0\n b no{i}\n yes{i}: putn #1\n no{i}:\n");
        }
        // flags -> number NZCV without disturbing them
        let mut flags = String::from("flags: mov r4, #0\n");
        for (c, v) in [("mi", 8), ("eq", 4), ("hs", 2), ("vs", 1)] {
            flags += &format!("b{c} set{v}\n b next{v}\n set{v}: orr r4, r4, #{v}\n next{v}:\n");
        }
        let source = format!(".bits {width}\n in r1, #0\n in r2, #1\n{body}hlt\n{flags}putn r4\n ret\n");

        let max = max_value(width);
        let sign = max / 2 + 1;
        let pairs = [(0, 0), (1, 1), (sign, 1), (sign - 1, max), (max, max), (5, 3), (3, 5), (max - 2, 2)];
        let mut machines: Vec<Cpu> = cpus.iter().map(|&b| Cpu::new(b)).collect();
        for (a, b) in pairs {
            let mut want = Vec::new();
            let flags = |r: u128, c: bool, v: bool| {
                ((r & sign != 0) as u128) << 3 | ((r == 0) as u128) << 2 | (c as u128) << 1 | v as u128
            };
            let add = |x: u128, y: u128| {
                let full = x + y + 1 - 1;
                let r = full & max;
                let v = (x ^ r) & (y ^ r) & sign != 0;
                (r, full > max, v)
            };
            let adc = |x: u128, y: u128| {
                let full = x + y + 1;
                let r = full & max;
                (r, full > max, (x ^ r) & (y ^ r) & sign != 0)
            };
            let shift = b;
            for op in OPS {
                let (r, c, v) = match op {
                    "adds" => add(a, b),
                    "adcs" => adc(a, b),
                    "subs" | "sbcs" => adc(a, !b & max),
                    "rsbs" => adc(b, !a & max),
                    // logic keeps C (1) and V from the previous compare (0)
                    "ands" => (a & b, true, false),
                    "orrs" => (a | b, true, false),
                    "eors" => (a ^ b, true, false),
                    "bics" => (a & !b, true, false),
                    _ => {
                        let n = shift.min(200) as usize;
                        let bit = |i: usize| i < width && a >> i & 1 == 1;
                        let negative = a & sign != 0;
                        let r = match op {
                            "lsls" if n < width => a << n & max,
                            "lsrs" if n < width => a >> n,
                            "asrs" if n < width => (a >> n) | if negative { max & !(max >> n) } else { 0 },
                            "asrs" if negative => max,
                            _ => 0,
                        };
                        let c = if n == 0 {
                            true
                        } else {
                            match op {
                                "lsls" => n <= width && bit(width - n),
                                "lsrs" => bit(n - 1),
                                _ => bit(n - 1) || (n > width && negative),
                            }
                        };
                        (r, c, false)
                    }
                };
                want.push(r);
                want.push(flags(r, c, v));
            }
            let signed = |x: u128| (x ^ sign) as i128;
            let (sa, sb) = (signed(a), signed(b));
            let (difference, _, overflow) = adc(a, !b & max);
            let negative = difference & sign != 0;
            for holds in [
                a == b, a != b, a >= b, a < b, negative, !negative, overflow, !overflow,
                a > b, a <= b, sa >= sb, sa < sb, sa > sb, sa <= sb,
            ] {
                want.push(holds as u128);
            }
            for cpu in &mut machines {
                let got = numbers(cpu, &source, &[a, b]);
                assert_eq!(got, want, "{width}-bit program on {}-bit CPU, a={a} b={b}", cpu.bits);
            }
        }
    }
}

#[test]
fn stack_calls_data_and_big_constants() {
    let src = ".bits 128
        ldr r1, =0x123456789abcdef00000000000000001
        putn r1
        ldr r2, =-2
        putn r2
        mov r3, #-1
        putn r3
        mov a0, #values
        ldr r4, [a0, #1]
        putn r4
        mov r5, #7
        mov r6, #9
        bl swap
        putn r5
        putn r6
        putn sp
        hlt
    swap:
        push {r5, r6, lr}
        pop {r6}
        pop {r5, pc}
        .data
    values: .word 1, 340282366920938463463374607431768211455";
    let mut cpu = Cpu::new(128);
    let top = cpu.ram.words() as u128;
    // push stores r5 lowest, so this leaves r6 = 7 and r5 = 9
    assert_eq!(
        numbers(&mut cpu, src, &[]),
        [0x123456789abcdef00000000000000001, u128::MAX - 1, u128::MAX, u128::MAX, 9, 7, top]
    );
}

#[test]
fn data_is_fresh_each_run() {
    let mut cpu = Cpu::new(8);
    let write = ".bits 8\n mov a0, #100\n ldr r1, [a0]\n putn r1\n mov r1, #9\n str r1, [a0]\n hlt";
    assert_eq!(numbers(&mut cpu, write, &[]), [0]);
    assert_eq!(numbers(&mut cpu, write, &[]), [0]);
}

#[test]
fn assembler_errors() {
    let bad = |src: &str| assemble(&format!(".bits 4\n{src}"), 8).err().unwrap_or_default();
    assert!(bad("foo r1").contains("unknown instruction"));
    assert!(bad("mov r1, #16").contains("does not fit in 4 bits"));
    assert!(bad("mov r9, #1").contains("not a register"));
    assert!(bad("b nowhere").contains("nowhere"));
    assert!(bad("x:\nx:\nhlt").contains("twice"));
    assert!(bad("getc r1").contains("8 bits"));
    assert!(bad("host r1").contains("needs 2"));
    assert!(bad("hlt\nbad op").starts_with("line 3"));
    assert!(bad(&"nop\n".repeat(PROGRAM_WORDS + 1)).contains("instructions"));
    assert!(bad(".data\n.space 9999999").contains("data memory"));
    let big = assemble(".bits 8\n.data\n.space 9999", 8).unwrap();
    assert!(Cpu::new(8).check(&big).unwrap_err().contains("data memory"));
    assert!(assemble(".bits 8\n putc #';' ; comment\n .data\n .asciz \"a;b,c\"", 8).is_ok());
}
#[test]
fn ram_requirement() {
    let cpu = Cpu::new(8);
    let fits = assemble(".bits 8\n.ram 8K\n hlt", 8).unwrap();
    assert!(cpu.check(&fits).is_ok());
    let too_big = assemble(".bits 8\n.ram 1M\n hlt", 8).unwrap();
    assert!(cpu.check(&too_big).unwrap_err().contains("RAM"));
}

#[test]
fn disk_and_memory_size() {
    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(4096));
    let src = ".bits 32
        dsize a0
        putn a0
        msize a0
        putn a0
        ldr r1, =0x11223344
        mov a1, #100
        dstr r1, [a1]
        dldr r2, [a1]
        putn r2
        dldrb r3, [a1, #1]
        putn r3
        mov r4, #255
        dstrb r4, [a1, #3]
        dldr r2, [a1]
        putn r2
        hlt";
    assert_eq!(numbers(&mut cpu, src, &[]), [4096, 8192, 0x11223344, 0x33, 0xff223344]);
}

#[test]
fn exec_runs_a_file_and_comes_back() {
    let child = ".bits 8\n mov r0, #7\n mov a0, #3\n str r0, [a0]\n putn r0\n hlt\n";
    let mut disk = Disk::in_memory(4096);
    disk.write(0, child.as_bytes());
    let mut cpu = Cpu::new(16);
    cpu.disk = Some(disk);
    let src = format!(
        ".bits 16
        mov r5, #1234
        mov a0, #3
        mov r1, #99
        str r1, [a0]
        mov a1, #0
        exec r2, a1, #{}
        putn r2
        putn r5
        ldr r3, [a0]
        putn r3
        mov a1, #2000
        exec r2, a1, #4
        putn r2
        hlt",
        child.len()
    );
    let (_, io) = run_on(&mut cpu, &src, &[], "");
    assert_eq!(io.numbers, [7, 0, 1234, 99, 1]);
}

#[test]
fn operating_system() {
    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(8192));
    let typed = "copy con x.asm\n.bits 8\nputc #'Q'\n.\nasm x\ndir\n";
    let program = assemble(include_str!("../programs/tdos.asm"), 32).unwrap();
    cpu.load(&program);
    let mut io = Test { input: typed.bytes().collect(), ..Test::default() };
    assert!(cpu.run(&[], Some(1_000_000), &mut io, |_| {}).halted);
    let text = String::from_utf8_lossy(&io.text).into_owned();
    assert!(text.contains("asm x\nQ"), "{text}");
    assert!(text.contains("X.ASM"), "{text}");

    // the file is still there after a restart
    let mut io = Test { input: "asm x.asm\n".bytes().collect(), ..Test::default() };
    assert!(cpu.run(&[], Some(1_000_000), &mut io, |_| {}).halted);
    assert!(String::from_utf8_lossy(&io.text).contains("asm x.asm\nQ"));
}
/// Put a host file name in RAM at `at`, one character per word, and point
/// control-block word 3 (at `block`) at it.
fn put_host_name(ram: &mut crate::devices::Ram, block: u64, at: u64, name: &str) {
    for (i, b) in name.bytes().enumerate() {
        ram.write(at + i as u64, b as u128);
    }
    ram.write(at + name.len() as u64, 0);
    ram.write(block + 3, at as u128);
}

#[test]
fn host_files_copy_to_and_from_the_disk() {
    use crate::devices::Ram;
    use crate::host::{self, EXPORT, IMPORT, SIZE};
    let dir = std::env::temp_dir().join(format!("transistor-cpu-host-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (source, copy) = (dir.join("source file.txt"), dir.join("copy.txt"));
    std::fs::write(&source, b"from the host\n").unwrap();
    let source_name = source.to_str().unwrap().to_string();
    let copy_name = copy.to_str().unwrap().to_string();

    let mut ram = Ram::new(8192, 5);
    let mut disk = Disk::in_memory(4096);
    let block = 0u64;
    let set = |ram: &mut Ram, operation: u128, at: u128, length: u128| {
        ram.write(block, operation);
        ram.write(block + 1, at);
        ram.write(block + 2, length);
    };

    put_host_name(&mut ram, block, 100, &source_name);
    set(&mut ram, SIZE, 0, 0);
    host::run(&mut ram, Some(&mut disk), block).unwrap();
    let size = ram.read(block + 2) as u64;
    assert_eq!(size, 14);

    set(&mut ram, IMPORT, 512, size as u128);
    host::run(&mut ram, Some(&mut disk), block).unwrap();
    let mut back = [0u8; 14];
    disk.read(512, &mut back);
    assert_eq!(&back, b"from the host\n");

    put_host_name(&mut ram, block, 100, &copy_name);
    set(&mut ram, EXPORT, 512, size as u128);
    host::run(&mut ram, Some(&mut disk), block).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), b"from the host\n");

    // a missing file and a folder are reported, not copied
    put_host_name(&mut ram, block, 100, dir.join("missing").to_str().unwrap());
    set(&mut ram, SIZE, 0, 0);
    assert!(host::run(&mut ram, Some(&mut disk), block).unwrap_err().contains("missing"));
    put_host_name(&mut ram, block, 100, dir.to_str().unwrap());
    assert!(host::run(&mut ram, Some(&mut disk), block).unwrap_err().contains("not a file"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn operating_system_copies_files_with_the_host() {
    let dir = std::env::temp_dir().join(format!("transistor-cpu-os-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (source, copy) = (dir.join("note in.txt"), dir.join("exported.txt"));
    std::fs::write(&source, b"typed by the host\n").unwrap();
    let typed = format!(
        "import note \"{}\"\ntype note\nexport note {}\nexit\n",
        source.display(),
        copy.display()
    );
    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(8192));
    let program = assemble(include_str!("../programs/tdos.asm"), 32).unwrap();
    cpu.load(&program);
    let mut io = Test { input: typed.bytes().collect(), ..Test::default() };
    assert!(cpu.run(&[], Some(5_000_000), &mut io, |_| {}).halted);
    let text = String::from_utf8_lossy(&io.text).into_owned();
    assert!(text.contains("typed by the host\n"), "{text}");
    assert_eq!(std::fs::read(&copy).unwrap(), b"typed by the host\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn operating_system_runs_programs_of_any_width_and_ram() {
    // a 64-bit program with 16K of RAM, run by a 32-bit operating system
    // that was started with 8K: the program gets the RAM it asks for
    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(8192));
    let typed = "copy con w.asm\n.bits 64\n.ram 16K\nmsize a0\nputn a0\nhlt\n.\nasm w\n";
    let program = assemble(include_str!("../programs/tdos.asm"), 32).unwrap();
    cpu.load(&program);
    let mut io = Test { input: typed.bytes().collect(), ..Test::default() };
    assert!(cpu.run(&[], Some(5_000_000), &mut io, |_| {}).halted);
    let text = String::from_utf8_lossy(&io.text).into_owned();
    assert!(text.contains("asm w\n"), "{text}");
    assert_eq!(io.numbers, [16384]);
}

#[test]
fn operating_system_passes_numbers_to_in_ports() {
    // `ASM name 5 200` gives the program the same numbers as `--in 5,200`
    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(8192));
    // the program runs on the 32-bit root, so 300 is a whole number for the chip
    let typed = "copy con i.asm\n.bits 8\nin r0, #0\nputn r0\nin r1, #1\nputn r1\nhlt\n.\nasm i 5 200\nasm i 300\nasm i 1 2 3 4 5 6 7 8 9 10 11\n";
    let program = assemble(include_str!("../programs/tdos.asm"), 32).unwrap();
    cpu.load(&program);
    let mut io = Test { input: typed.bytes().collect(), ..Test::default() };
    assert!(cpu.run(&[], Some(5_000_000), &mut io, |_| {}).halted);
    // 300 is cut to 8 bits, as any value in an 8-bit register is
    assert_eq!(io.numbers, [5, 200, 44, 0]);
    let text = String::from_utf8_lossy(&io.text).into_owned();
    assert!(text.contains("this CPU has 10 input ports, but 11 numbers were given"), "{text}");
}