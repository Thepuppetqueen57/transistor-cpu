//! Tests for T: the messages it gives, and the results of programs run on
//! the simulated CPU.

use super::transpile;
use crate::asm::{assemble, required_bits};
use crate::cpu::{Cpu, Io};
use std::collections::VecDeque;

#[derive(Default)]
struct Out {
    input: VecDeque<u8>,
    text: Vec<u8>,
    numbers: Vec<u128>,
}

impl Io for Out {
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

fn compile(source: &str) -> Result<String, String> {
    transpile("test.t", source, &mut |_| Ok(None))
}

/// Compile a program and run it. Returns the numbers it printed and its text.
fn run(source: &str, typed: &str) -> (Vec<u128>, String) {
    let asm = compile(source).unwrap_or_else(|e| panic!("{e}"));
    let bits = required_bits(&asm).unwrap();
    let program = assemble(&asm, bits).unwrap_or_else(|e| panic!("{e}\n{asm}"));
    let mut cpu = Cpu::new(bits);
    cpu.load(&program);
    let mut io = Out { input: typed.bytes().collect(), ..Out::default() };
    let outcome = cpu.run(&[], Some(20_000_000), &mut io, |_| {});
    assert!(outcome.halted, "did not halt\n{asm}");
    (io.numbers, String::from_utf8_lossy(&io.text).into_owned())
}

#[test]
fn messages_point_at_the_line() {
    let e = compile("fn main() {\n    putn(x);\n}").unwrap_err();
    assert_eq!(e, "test.t:2: 'x' is not defined");

    let e = compile(".bits 4\nfn main() { putn(20); }").unwrap_err();
    assert_eq!(e, "test.t:2: 20 does not fit in 4 bits");

    let e = compile("fn main() { nope(); }").unwrap_err();
    assert_eq!(e, "test.t:1: there is no function called 'nope'");

    let e = compile("fn main() { break; }").unwrap_err();
    assert_eq!(e, "test.t:1: break is only allowed inside a loop");

    let e = compile("fn main() { let = 5; }").unwrap_err();
    assert_eq!(e, "test.t:1: expected a name but found '='");

    let e = compile("fn helper() { }").unwrap_err();
    assert!(e.contains("needs a function fn main()"), "{e}");

    let e = compile("fn main() { let x = 1; let x = 2; }").unwrap_err();
    assert_eq!(e, "test.t:1: 'x' is already defined here");
}

#[test]
fn imports_are_found_on_the_disk() {
    let util = "fn double(x) { return x + x; }\nconst TEN = 10;";
    let asm = transpile("main.t", "import \"util.t\";\nfn main() { putn(double(TEN)); }", &mut |name| {
        Ok((name == "util.t").then(|| util.to_string()))
    })
    .unwrap();
    assert!(asm.contains("f_double:"), "{asm}");

    let e = transpile("main.t", "import \"missing.t\";\nfn main() { }", &mut |_| Ok(None)).unwrap_err();
    assert_eq!(e, "main.t:1: there is no file called missing.t");
}

#[test]
fn arithmetic_and_precedence() {
    let (numbers, _) = run(
        "fn main() {
            putn(2 + 3 * 4);
            putn(100 / 7);
            putn(100 % 7);
            putn(6 * 7);
            putn(1 << 3 | 1);
            putn(-1 & 15);
            putn(!0 + !5);
        }",
        "",
    );
    assert_eq!(numbers, [14, 14, 2, 42, 9, 15, 1]);
}

#[test]
fn functions_recursion_and_locals() {
    let (numbers, _) = run(
        "fn fib(n) {
            if (n < 2) { return n; }
            return fib(n - 1) + fib(n - 2);
        }
        fn add3(a, b, c) {
            let s = a + b;
            return s + c * 1;
        }
        fn main() {
            putn(fib(7));
            putn(add3(1, 2, 3));
        }",
        "",
    );
    assert_eq!(numbers, [13, 6]);
}

#[test]
fn loops_break_continue_and_compound_assignment() {
    let (numbers, _) = run(
        "fn main() {
            let total = 0;
            for (let i = 0; i < 10; i += 1) {
                if (i == 3) { continue; }
                if (i == 7) { break; }
                total += i;
            }
            putn(total);
            let n = 5;
            while (n != 0) { n -= 1; }
            putn(n);
        }",
        "",
    );
    assert_eq!(numbers, [18, 0]);
}

#[test]
fn globals_arrays_and_text() {
    let (numbers, text) = run(
        "let count = 0;
        let buf[4];
        fn main() {
            for (let i = 0; i < 4; i += 1) {
                buf[i] = i * i;
                count += buf[i];
            }
            putn(count);
            putn(buf[3]);
            puts(\"hi\");
            putc('!');
            putc(10);
            putn(getc());
            putn(getc());
        }",
        "x",
    );
    assert_eq!(numbers, [14, 9, 120, 0]);
    assert_eq!(text, "hi!\n");
}

#[test]
fn width_wraps_at_bits() {
    let (numbers, _) = run(
        ".bits 4
        .ram 16K
        fn main() {
            let x = 15;
            putn(x + 1);
            putn(x * 2);
        }",
        "",
    );
    assert_eq!(numbers, [0, 14]);
}

#[test]
fn division_by_zero_stops_with_a_message() {
    let (numbers, text) = run("fn main() { putn(5 / 0); putn(1); }", "");
    assert!(numbers.is_empty());
    assert_eq!(text, "Divide by zero\n");
}

#[test]
fn built_in_memory_and_exit() {
    let (numbers, _) = run("fn main() { poke(100, 7); putn(peek(100)); exit(); putn(1); }", "");
    assert_eq!(numbers, [7]);
}

/// The `tlang` command of TransistorDOS: type a T program in with COPY CON,
/// run it, save it as assembly, run that, and check the error messages.
#[test]
fn the_tlang_command_in_transistordos() {
    use crate::asm::assemble as assemble_asm;
    use crate::devices::Disk;

    let program = "\
.bits 8
fn main() {
    putn(input(0) + input(1));
    putn(6 * 7);
    puts(\"ok\\n\");
}
.
";
    let bad = "copy con bad.t\n.bits 8\nfn main() { putn(q); }\n.\n";
    let typed = format!(
        "copy con t.t\n{program}tlang t.t --run 5 200\ntlang t.t out.asm\nasm out\ndir\n{bad}tlang bad.t --run\ntlang t.t\n"
    );

    let mut cpu = Cpu::new(32);
    cpu.disk = Some(Disk::in_memory(16384));
    let os = assemble_asm(include_str!("../../programs/tdos.asm"), 32).unwrap();
    cpu.load(&os);
    let mut io = Out { input: typed.bytes().collect(), ..Out::default() };
    let outcome = cpu.run(&[], Some(50_000_000), &mut io, |_| {});
    assert!(outcome.halted, "the operating system did not halt");
    let text = String::from_utf8_lossy(&io.text).into_owned();

    // --run gives the program its numbers and runs it; the saved file runs
    // with no numbers, so its inputs are 0
    assert_eq!(io.numbers, [205, 42, 0, 42], "{text}");
    assert!(text.contains("ok\n"), "{text}");
    assert!(text.contains("1 file(s) copied"), "{text}");
    // --run saves nothing: the only new files are T.T and OUT.ASM
    assert!(text.contains("5 file(s)"), "{text}"); // the 3 starter files, T.T and OUT.ASM
    assert!(text.contains("OUT.ASM"), "{text}");
    assert!(!text.contains("T.ASM"), "{text}");
    // a wrong program is reported with its file name and line, and nothing is made
    assert!(text.contains("BAD.T:2: 'q' is not defined\n"), "{text}");
    assert!(!text.contains("BAD.ASM"), "{text}");
    // without --RUN or an output name the command is a syntax error
    assert!(text.contains("Syntax error\n"), "{text}");
}
