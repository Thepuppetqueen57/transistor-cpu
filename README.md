# transistor-cpu

A programmable 1 to 128 bit computer simulated at the transistor level. No dependencies.
Every transistor is an individual object; program memory, data memory,
registers and the ALU are all built from them. You write assembly, the
assembler turns it into machine code, and that code is loaded into the
transistor-built program memory and executed.

```
cargo run --release                          # asks for the bit width, then a prompt
cargo run --release -- --bits 8 prog.asm     # assemble and run a file
cargo run --release -- --bits 8 --in 48,18 --trace programs/gcd.asm
cargo run --release -- --bits 8 "1000 * 1000"   # built-in calculator, one sum (any size up to 128 bits)
cargo run --release -- --netlist             # list every transistor
cargo test --release                         # ~2 minutes
cargo test --release -- --ignored            # also 128-bit operands on wide CPUs (slow)
```

Options: `--bits N` (1 to 128, default 16 when not asking), `--in A,B,C,D` (input
ports), `--trace` (print each instruction and the registers before it runs),
`--limit N` (stop after N cycles, default 20000).

At the calculator prompt: `load FILE`, `asm` (type a program, end with `end`), `run`,
`in A B C D`, `trace on|off`, `limit N`, `list`, `help`, `quit`. A line starting
with a digit, like `7/3`, runs the built-in calculator program.

## The machine

- Registers `r0` to `r7`, each N bits wide (N = 1 to 128). All start at 0 on every run.
- Two 8-bit index registers, `X` and `Y`, whatever N is. `X` points into data
  memory and `Y` counts loops. They are what lets even a 1-bit CPU work on
  numbers stored as many chunks.
- Program memory: 256 instructions of 16 bits. Unused words are `hlt`.
- Data memory: addressed as `X + offset` (offset 0 to 255). Its size depends on
  N: `max(16, 4*chunks+1)` words of N bits, where `chunks` is how many N-bit
  pieces a 128-bit number needs (capped at 60). Cleared at the start of every run.
- Flags: **Z** (result was zero) and **C** (carry out; after a subtraction or
  compare it means *borrow*, i.e. the first number was smaller, unsigned).
- Input ports (set with `--in` / `in`): `2*chunks + 2` of them, at least 4.
  An output (`out`) that prints each value as it is sent.
- Numbers are unsigned, 0 to 2^N - 1; arithmetic wraps and sets C.

## Numbers bigger than the CPU

A CPU only adds N bits at a time, so a bigger number is split into N-bit
chunks, least significant first, the way a 64-bit CPU keeps a 128-bit integer
as two halves. `add` then `adc` pass the carry from chunk to chunk; `sub` and
`sbc` do the same with borrows. `X`, `Y`, `addx`, `cmpx` and `djnz` never touch
the carry flag, so a loop over chunks can keep a carry alive from one pass to
the next. The calculator (`programs/calc.asm`) uses this to add, subtract,
multiply (shift and add) and divide (long division) numbers of up to 128 bits
on any CPU width, for example 1000*1000 on an 8-bit CPU (2 chunks) or
12345*6789 on a 4-bit one. Narrow CPUs take 60 chunks at most, so a 1-bit CPU
handles up to 60-bit numbers and a 2-bit CPU up to 120.

## Instructions

| instruction | effect | flags |
|---|---|---|
| `ldi rd, n` | rd = n (0 to 255, must fit in N bits) | |
| `mov rd, rs` | rd = rs | |
| `add rd, rs` / `adc rd, rs` | rd += rs (adc also adds C) | Z C |
| `sub rd, rs` / `sbc rd, rs` | rd -= rs (sbc also subtracts C) | Z C |
| `addi rd, n` / `subi rd, n` | add or subtract an immediate | Z C |
| `cmp rd, rs` / `cmpi rd, n` | subtract but only set flags | Z C |
| `and` / `or` / `xor rd, rs` | bitwise | Z, C=0 |
| `not rd` | rd = ~rd | Z, C=0 |
| `shr rd` | rd >>= 1, C = bit shifted out | Z C |
| `ld rd, [x+n]` / `st [x+n], rd` | read / write data memory at X + n | |
| `ldx n` / `addx n` / `ldy n` | X = n, X += n (wraps at 256), Y = n | |
| `cmpx n` | Z = (X == n); carry untouched | Z |
| `djnz label` | Y -= 1; jump if Y is not 0 | |
| `in rd, port` / `in rd, [x+n]` | rd = input port n, or port X + n (n up to 127) | |
| `out rd` | send rd to the output | |
| `jmp` `jz` `jnz` `jc` `jnc` `ja` `jbe` `label` | jumps (`ja` = unsigned above, `jbe` = below or equal) | |
| `hlt` | stop | |

Shorthands: `inx`, `dex`, `nop`, `shl rd`, `inc rd`, `dec rd`, `clr rd`, `tst rd`, and the
jump names `je` `jne` `jb` (= `jc`) `jae` (= `jnc`). The constants `bits`
(the width) and `max` (largest number) can be used as numbers, and so can
expressions like `4*bits+1`. Numbers can be written `0x1f` or `0b101`. Comments start with `;`. Labels end with `:`.

After `cmp a, b`: equal -> `jz`; a < b -> `jc`; a >= b -> `jnc`; a > b -> `ja`.

Examples are in `programs/`: `fibonacci`, `gcd`, `primes`, `memory_sum`, and
`calc` (the built-in big-number calculator; the CPU has no multiplier or
divider, so it multiplies by shift-and-add and divides by long division).

## Files

| file | contents |
|---|---|
| `src/sim.rs` | NMOS/PMOS transistors, wires, and the switch-level solver |
| `src/gates.rs` | CMOS gates, muxes, decoder, adder, latches, flip-flops, memory |
| `src/cpu.rs` | registers, ALU, flags, program counter, decoder, memories |
| `src/asm.rs` | the assembler |
| `src/calc.rs` | calculator front end |
| `src/main.rs` | command line, prompt and tests |

Everything the CPU does comes from transistors switching. Ordinary Rust only
simulates the switches, flips the clock and input pins, writes programs in
through the loader pins, and reads the output wires.

This is a logical switch model: it does not simulate voltages or timing.
