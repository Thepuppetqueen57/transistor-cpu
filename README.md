# transistor-cpu

A programmable 1 to 128 bit computer simulated at the transistor level. No dependencies.
Every transistor is an individual object; program memory, data memory,
registers and the ALU are all built from them. You write ARM-style assembly,
the assembler turns it into machine code, and that code is loaded into the
transistor-built memory and executed.

```
cargo run --release                             # asks for the bit width, then a prompt
cargo run --release -- programs/hello.asm       # run a program on the CPU it asks for
cargo run --release -- --bits 64 prog.asm       # run it on a wider CPU
cargo run --release -- --in 48,18 --trace programs/gcd.asm
cargo run --release -- --bits 8 "1000 * 1000"   # built-in calculator, one sum
cargo run --release -- --netlist                # list every transistor
cargo test --release                            # ~3 minutes
cargo test --release -- --ignored               # also 128-bit operands on wide CPUs (slow)
```

Options: `--bits N` (1 to 128), `--in A,B,C` (number inputs), `--trace`,
`--limit N` (stop after N cycles; there is no limit by default).
A program's output goes to stdout; load messages, trace and the register
summary go to stderr.

At the prompt: `load FILE`, `asm` (type a program, end with `end`), `run`,
`in A B C`, `trace on|off`, `limit N|off`, `list`, `help`, `quit`. A line
starting with a digit, like `7/3`, runs the built-in calculator.

## Program width: `.bits`

Every program starts with `.bits N` (1 to 128). It runs on any CPU with N bits
or more, and is refused on anything narrower.

It also behaves the same everywhere. The loader tells the chip the program's
width, and the CPU does data arithmetic, shifts and flags at exactly that
width. A `.bits 4` program on a 128-bit CPU still wraps at 15.

## Registers

| registers | width | use |
|---|---|---|
| `r0` - `r7` | the program's `.bits` | data |
| `a0` - `a5` | 16 bits, on every CPU | addresses, characters, counters |
| `sp`, `lr` | 16 bits | stack pointer, return address |

The `a` registers are why a 1-bit program can still print text and call
subroutines. Which width an instruction uses is decided by its first
(destination) register. Values moved into an `r` register are cut to `.bits`.

Flags are ARM's **N Z C V**. As on ARM, only `cmp`, `cmn`, `tst` and
instructions ending in `s` change them, and after a subtraction C=1 means *no*
borrow.

Memory is 1024 instructions of 32 bits, plus a separate 512 words of data
(each at least 16 bits). The stack starts at the top of data memory and grows down.

## Instructions

`op2` is a register or `#number` (up to 65535).

| instruction | effect |
|---|---|
| `mov rd, op2` / `mvn rd, op2` | copy / copy inverted (`movs`, `mvns` set N Z) |
| `add` `adc` `sub` `sbc` `rsb` `rd, rn, op2` | arithmetic (`rsb` is op2 - rn) |
| `and` `orr` `eor` `bic` `rd, rn, op2` | logic (`bic` is rn AND NOT op2) |
| `lsl` `lsr` `asr` `rd, rn, op2` | shifts |
| `cmp` `cmn` `tst` `rn, op2` | set flags only |
| `ldr rd, [rn]` / `[rn, #off]` / `[rn, rm]` | load from data memory |
| `str rd, [...]` | store to data memory |
| `b label` | jump |
| `beq bne bhs blo bmi bpl bvs bvc bhi bls bge blt bgt ble` | conditional jumps |
| `cbz rn, label` / `cbnz rn, label` | jump if zero / not zero, flags untouched |
| `bl label` / `bx rm` / `ret` | call, jump to register, return |
| `hlt` | stop |

Add `s` to an arithmetic, logic or shift instruction to set the flags. With two
operands the destination is also the first source: `add r0, #1`.

Built by the assembler from the above: `nop`, `neg`, `push {r0, r2-r4, lr}`,
`pop {r0, r2-r4, pc}`, and `ldr rd, =value` for constants of any size.
`push` and `pop` with `pc` overwrite `lr`, so save it if you still need it.

There is no hardware multiply or divide; do them in software, as `calc.asm` does.

## Input and output

| instruction | effect |
|---|---|
| `getc rd` | wait for one byte. C=1 if one arrived, C=0 at end of input |
| `pollc rd` | same, but don't wait: C=0 if nothing has been typed |
| `putc op2` | write one byte (`putc #'A'`, `putc a0`) |
| `putn op2` | write a number in decimal, then a newline |
| `sleep op2` | pause for that many milliseconds |
| `in rd, op2` | read number input port op2 (set with `--in`) |

Below `.bits 8`, read characters into an `a` register. `pollc` cannot tell "end
of input" from "nothing yet", so programs that wait on it need a real keyboard.

Put `.raw` in a program to get key presses one at a time without echo (needs a
Unix-like terminal with `stty`). Ctrl-C stops it and restores the terminal.
Colours and cursor movement are ANSI codes: `\e` in a string.

## Assembler syntax

- Comments start with `;` or `//`. Labels end with `:`.
- `.data` / `.text` switch sections. In `.data`: `.word`, `.byte`, `.space n`,
  `.ascii "..."`, `.asciz "..."` (ends with 0). One byte per word.
- `.equ name, value` defines a constant. `bits` and `max` are predefined.
- Numbers: `10`, `0x1f`, `0b101`, `'a'`, and expressions with `+ - *`.

## Examples (`programs/`)

| file | `.bits` | shows |
|---|---|---|
| `hello` | 1 | text input and output, a subroutine |
| `rot13` | 8 | a filter for piped text |
| `guess` | 8 | a game: stack, number parsing, random numbers |
| `keys` | 8 | real-time keyboard control with `.raw` |
| `fibonacci`, `gcd`, `primes`, `memory_sum` | 4 - 8 | arithmetic and memory |
| `calc` | native | the built-in big-number calculator |

## Limits

Any terminal program is possible only within the memory above and the terminal:
there are no files or command-line arguments. The simulator is also slow, on the
order of a couple of thousand instructions per second on an 8-bit CPU and several
times slower at 128 bits, so keep interactive programs small.

## Files

| file | contents |
|---|---|
| `src/sim.rs` | NMOS/PMOS transistors, wires, and the switch-level solver |
| `src/gates.rs` | CMOS gates, muxes, decoder, adder, latches, flip-flops, memory |
| `src/cpu.rs` | registers, ALU, shifter, flags, program counter, memories |
| `src/asm.rs` | the assembler |
| `src/console.rs` | terminal input and output |
| `src/calc.rs` | calculator front end |
| `src/main.rs` | command line and prompt |
| `src/tests.rs` | tests |

Everything the CPU does comes from transistors switching. Ordinary Rust only
simulates the switches, flips the clock and input pins, writes programs in
through the loader pins, reads the output wires and drives the terminal.

This is a logical switch model: it does not simulate voltages or timing.