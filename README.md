# transistor-cpu

A programmable 1 to 128 bit computer simulated at the transistor level. No dependencies.
Every transistor is an individual object; program memory, registers and the
ALU are all built from them. RAM and the disk are separate devices on the
CPU's bus, modelled by behaviour, so they can be gigabytes. You write ARM-style assembly,
the assembler turns it into machine code, and that code is loaded into the
transistor-built memory and executed.

```
cargo run --release                             # asks for width, RAM (and disk), then a prompt
cargo run --release -- programs/tdos.asm        # boot TransistorDOS
cargo run --release -- programs/hello.asm       # run a program on the CPU it asks for
cargo run --release -- --bits 64 prog.asm       # run it on a wider CPU
cargo run --release -- --in 48,18 --trace programs/gcd.asm
cargo run --release -- --bits 8 "1000 * 1000"   # built-in calculator, one sum
cargo run --release -- --netlist                # list every transistor
cargo test --release                            # ~3 minutes
cargo test --release -- --ignored               # also 128-bit operands on wide CPUs (slow)
```

Options: `--bits N` (1 to 128), `--in A,B,C` (number inputs), `--trace`,
`--limit N` (stop after N cycles; there is no limit by default),
`--ram SIZE`, `--disk PATH`, `--disk-size SIZE`.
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
| `a0` - `a5` | 40 bits, on every CPU | addresses, characters, counters |
| `sp`, `lr` | 40 bits | stack pointer, return address |

The `a` registers are why a 1-bit program can still print text and call
subroutines. Which width an instruction uses is decided by its first
(destination) register. Values moved into an `r` register are cut to `.bits`.

Flags are ARM's **N Z C V**. As on ARM, only `cmp`, `cmn`, `tst` and
instructions ending in `s` change them, and after a subtraction C=1 means *no*
borrow.

Program memory is 2048 instructions of 32 bits.

## RAM and disk

**RAM** is separate from program memory. It is addressed in words (at least 40
bits each, so one word takes `max(bits, 40)` bits, rounded up to bytes). You
choose its size at startup: 8 KB up to three quarters of the host's RAM. It is
cleared before each run, and the stack starts at its end. A program states the
least it needs near the top:

```
.bits 8
.ram 16K        ; optional, 8K if left out
```

When a `.asm` file is run from the command line without `--ram`, it gets what
it asks for.

**Disk** is the file `disk.img` in the project root. If it does not exist you
are asked how big to make it (4 KB to 4 GB). Its contents persist between runs.
Delete the file to start over.

## TransistorDOS

`programs/tdos.asm` is a small MS-DOS style OS: `HELP DIR TYPE COPY DEL REN
ECHO CLS VER MEM CALC COLOR FORMAT ASM IMPORT EXPORT REM EXIT`, plus `.BAT`
files. Create a file with `COPY CON NAME` and finish with Ctrl-Z or a line
holding just `.`. `ASM NAME 5 200` assembles and runs `NAME.ASM` from the disk, and gives it
the CPU and RAM its `.bits` and `.ram` ask for, as the command line does. The
numbers after the name are the `in` ports, as `--in 5,200` is on the command
line; from the OS they are whole numbers up to 32 bits, at most 128 of them. Ctrl-C stops that program
and returns to the prompt; at the prompt it quits the emulator.

Files move between the disk and the host with two commands. The host file
name is the rest of the line, so it may contain spaces, and quotes around it
are optional:

```
IMPORT NAME C:\Users\me\notes.txt     ; host file -> disk file NAME (Windows)
IMPORT NOTES "/home/me/my notes.txt"   ; the same on macOS or Linux
EXPORT NAME /tmp/out.asm               ; disk file NAME -> host file
```

`IMPORT` replaces a disk file of the same name, as `COPY` does. `EXPORT`
replaces an existing host file. A relative host name starts in the folder the
emulator was started from.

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
| `dldr rd, [...]` / `dstr rd, [...]` | load / store 4 bytes on the disk (byte address) |
| `dldrb rd, [...]` / `dstrb rd, [...]` | load / store 1 byte on the disk |
| `dsize rd` / `msize rd` | size of the disk / RAM in bytes |
| `exec rd, rn, op2` | assemble and run the source at disk address rn, op2 bytes long |
| `host rd, rn` | copy between the disk and a host file, control block at rn (see below) |
| `inputs rn` | set the numbers the next `exec` gets on its `in` ports: rn is a RAM block, a count then the numbers |

`exec` raises a pin, and the loader outside the chip does the assembling. It
saves the chip and RAM, runs the new program with the RAM it asks for, then
restores the caller. A program that is wider than the caller gets a CPU of its
own width, and shares the disk while it runs. rd gets 0 (ran), 1 (could not
start) or 2 (stopped with Ctrl-C).

`host rd, rn` copies files between the disk and the host computer (macOS,
Linux or Windows). rn is the address of a control block in RAM, four words:
the operation (0 = size of a host file, 1 = copy it onto the disk, 2 = copy a
disk file out), the disk address, the length (filled in by operation 0), and
the RAM address of the host file name, one character per word, ending in 0.
rd gets 0 if it worked, or 1 and a message. `IMPORT` and `EXPORT` in
TransistorDOS are built on it.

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

There are no command-line arguments to the programs in the OS: numbers come from
`ASM name n1 n2 ...`, and an `exec` that gets none reads 0 from every `in` port.
The simulator is slow, on the order of hundreds to a
couple of thousand instructions per second, so keep interactive programs small.

## Files

| file | contents |
|---|---|
| `src/sim.rs` | NMOS/PMOS transistors, wires, and the switch-level solver |
| `src/gates.rs` | CMOS gates, muxes, decoder, adder, latches, flip-flops, memory |
| `src/cpu.rs` | registers, ALU, shifter, flags, program counter, memories |
| `src/asm.rs` | the assembler |
| `src/devices.rs` | RAM and disk |
| `src/host.rs` | copying files between the disk and the host |
| `src/console.rs` | terminal input and output |
| `src/calc.rs` | calculator front end |
| `src/main.rs` | command line and prompt |
| `src/tests.rs` | tests |

Everything the CPU does comes from transistors switching. Ordinary Rust only
simulates the switches, flips the clock and input pins, writes programs in
through the loader pins, reads the output wires and drives the terminal.

This is a logical switch model: it does not simulate voltages or timing.