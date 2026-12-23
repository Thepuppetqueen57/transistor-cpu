//! A programmable 1 to 128 bit CPU, wired entirely out of transistors.
//!
//! One instruction runs per clock cycle:
//!   PC -> program memory -> decoder -> registers -> ALU/memory -> write back
//!
//! There are two kinds of register. r0-r7 are data registers, as wide as the
//! CPU. a0-a5, sp and lr are address registers, always 40 bits, so even a
//! 1-bit CPU can point at memory, call subroutines and handle characters.
//! (They are `ADDR_BITS` = 40 bits wide, enough for any RAM or disk.)
//!
//! A program says how many bits it was written for. The `mask` pins carry
//! that width into the chip, which then does data arithmetic, flags and
//! write-back at exactly that width, however wide the CPU really is.

use crate::asm::*;
use crate::devices::{max_ram, size_text, Disk, Ram, MIN_RAM};
use crate::gates::Bus;
use crate::host;
use crate::sim::{Circuit, Node, GND, VDD};

pub const MAX_BITS: usize = 128;
pub const REGISTERS: usize = 16;
/// How deeply programs may `exec` one another.
const MAX_DEPTH: usize = 8;
/// Largest source file `exec` will assemble.
const MAX_SOURCE: u64 = 64 << 20;

/// Bytes of RAM one data word takes on a CPU of this width.
pub fn word_bytes(bits: usize) -> usize {
    bits.max(ADDR_BITS).div_ceil(8)
}

/// How many `bits`-wide chunks the calculator may need for one operand:
/// enough for 128 bits, but never more than 60.
pub fn max_chunks(bits: usize) -> usize {
    128usize.div_ceil(bits).min(60)
}

/// Number of number-input ports (`in`).
pub fn port_count(bits: usize) -> usize {
    2 * max_chunks(bits) + 2
}

/// Everything outside the chip that a program can talk to.
pub trait Io {
    /// The next input byte. With `wait`, block until there is one; without,
    /// return `None` straight away if nothing has been typed.
    fn getc(&mut self, wait: bool) -> Option<u8>;
    fn putc(&mut self, byte: u8);
    fn putn(&mut self, value: u128);
    fn sleep(&mut self, milliseconds: u16);
    /// Switch key-at-a-time input on or off (for programs run by `exec`).
    fn set_raw(&mut self, _raw: bool) {}
    /// Start a new line if the output is in the middle of one.
    fn fresh_line(&mut self) {}
    /// Forget a Ctrl-C, after it has stopped a program run by `exec`.
    fn clear_interrupt(&mut self) {}
    /// True if the user asked to stop the program.
    fn interrupted(&self) -> bool {
        false
    }
}

pub struct Cpu {
    pub circuit: Circuit,
    /// Width of the data registers and number inputs.
    pub bits: usize,
    phi1: Node,
    phi2: Node,
    reset: Node,
    // program loader pins
    prog_write: Node,
    prog_addr: Bus,
    prog_data: Bus,
    /// The stack pointer's value after reset: the end of RAM.
    stack_top: Bus,
    // the external bus: RAM, disk and the program loader
    bus_in: Bus,
    bus_addr: Bus,
    bus_out: Bus,
    value_n: Bus,
    operand2: Bus,
    want: [Node; 11],
    /// Which bits the loaded program uses: the low `.bits` pins are high.
    mask: Bus,
    ports: Vec<Bus>,
    // terminal input
    in_byte: Bus,
    in_valid: Node,
    want_getc: Node,
    want_pollc: Node,
    // wires we look at from outside
    pc: Bus,
    registers: Vec<Bus>,
    flags: [Node; 4], // N Z C V
    halted: Node,
    out_reg: Bus,
    out_num: Node,
    out_sleep: Node,
    out_toggle: Node,
    /// What program memory currently holds.
    words: Vec<u32>,
    data: Vec<u128>,
    raw: bool,
    /// The numbers for the `in` ports of the next `exec`, set by `inputs`.
    pending_inputs: Vec<u128>,
    pub ram: Ram,
    pub disk: Option<Disk>,
}

/// What happened during one run.
pub struct Run {
    pub halted: bool,
    pub cycles: u64,
    pub switch_events: u64,
    pub registers: [u128; REGISTERS],
    pub negative: bool,
    pub zero: bool,
    pub carry: bool,
    pub overflow: bool,
}

/// OR over `i` of (`one_hot[i]` AND `bus[i]`): pick one bit out of a bus.
fn pick(c: &mut Circuit, one_hot: &[Node], bus: &[Node]) -> Node {
    let terms: Vec<Node> = one_hot.iter().zip(bus).map(|(&s, &b)| c.and(s, b)).collect();
    c.or_all(&terms)
}

fn extend(bus: &[Node], width: usize) -> Bus {
    (0..width).map(|i| bus.get(i).copied().unwrap_or(GND)).collect()
}

/// Can a chip of `bits` bits take these numbers on its `in` ports?
fn check_inputs(inputs: &[u128], bits: usize) -> Result<(), String> {
    let ports = port_count(bits);
    if inputs.len() > ports {
        return Err(format!("this CPU has {ports} input ports, but {} numbers were given", inputs.len()));
    }
    let max = max_value(bits);
    match inputs.iter().find(|&&n| n > max) {
        Some(n) => Err(format!("{n} is not a whole number from 0 to {max} ({bits}-bit)")),
        None => Ok(()),
    }
}

/// Print an error from the OS side of an instruction, on a line of its own.
fn report(io: &mut dyn Io, message: &str) {
    io.fresh_line();
    message.bytes().chain([b'\n']).for_each(|b| io.putc(b));
}

impl Cpu {
    pub fn new(bits: usize) -> Self {
        assert!((1..=MAX_BITS).contains(&bits), "bits must be 1 to {MAX_BITS}");
        // width of the internal buses
        let w = bits.max(ADDR_BITS);
        let mut c = Circuit::new();

        // ----- pins -----
        let phi1 = c.input();
        let phi2 = c.input();
        let reset = c.input();
        let prog_write = c.input();
        let prog_addr = c.inputs(PC_BITS);
        let prog_data = c.inputs(32);
        let stack_top = c.inputs(ADDR_BITS);
        let bus_in = c.inputs(w);
        let mask = c.inputs(bits);
        let ports: Vec<Bus> = (0..port_count(bits)).map(|_| c.inputs(bits)).collect();
        let in_byte = c.inputs(8);
        let in_valid = c.input();
        let running = c.not(reset);

        // ----- state (outputs first, so logic can read them) -----
        let pc = c.wires(PC_BITS);
        let registers: Vec<Bus> = (0..REGISTERS)
            .map(|r| c.wires(if r < 8 { bits } else { ADDR_BITS }))
            .collect();
        let flags = [c.node(), c.node(), c.node(), c.node()];
        let [flag_n, flag_z, flag_c, flag_v] = flags;
        let halted = c.node();
        let out_reg = c.wires(w);
        let out_num = c.node();
        let out_sleep = c.node();
        let out_toggle = c.node();

        // ----- program memory: written by the loader pins, read by the PC -----
        let load_lines = c.decoder(&prog_addr);
        let prog_write_lines: Vec<Node> = load_lines.iter().map(|&l| c.and(prog_write, l)).collect();
        let program_words = c.memory(&prog_write_lines, &prog_data);
        let fetch_lines = c.decoder(&pc);
        let instruction = c.and_or(&fetch_lines, &program_words);
        let imm: Bus = instruction[0..16].to_vec();
        let rm: Bus = instruction[0..4].to_vec();
        let rd: Bus = instruction[16..20].to_vec();
        let rn: Bus = instruction[20..24].to_vec();
        let use_imm = instruction[24];
        let set_flags = instruction[25];
        let opcode: Bus = instruction[26..32].to_vec();

        // ----- decode -----
        let op = c.decoder_n(&opcode, OP_COUNT);
        let is = |code: u32| op[code as usize];
        let group = |c: &mut Circuit, codes: &[u32]| -> Node {
            let nodes: Vec<Node> = codes.iter().map(|&k| is(k)).collect();
            c.or_all(&nodes)
        };
        let memory_op = group(&mut c, &[OP_LDR, OP_STR, OP_DLDR, OP_DSTR, OP_DLDRB, OP_DSTRB]);
        let store_op = group(&mut c, &[OP_STR, OP_DSTR, OP_DSTRB]);
        let from_bus = group(&mut c, &[OP_LDR, OP_DLDR, OP_DLDRB, OP_DSIZE, OP_MSIZE, OP_EXEC, OP_HOST]);
        let adding_data = group(&mut c, &[OP_ADD, OP_ADC, OP_CMN]);
        let adding = c.or(adding_data, memory_op);
        let subtracting = group(&mut c, &[OP_SUB, OP_SBC, OP_RSB, OP_CMP]);
        let arith = c.or(adding, subtracting);
        let shifting = group(&mut c, &[OP_LSL, OP_LSR, OP_ASR]);
        let and_like = group(&mut c, &[OP_AND, OP_TST]);
        let input_op = group(&mut c, &[OP_GETC, OP_POLLC]);
        let output_op = group(&mut c, &[OP_PUTC, OP_PUTN, OP_SLEEP]);
        let writes = group(
            &mut c,
            &[
                OP_MOV, OP_MVN, OP_ADD, OP_ADC, OP_SUB, OP_SBC, OP_RSB, OP_AND, OP_ORR, OP_EOR,
                OP_BIC, OP_LSL, OP_LSR, OP_ASR, OP_LDR, OP_BL, OP_IN, OP_GETC, OP_POLLC, OP_DLDR,
                OP_DLDRB, OP_DSIZE, OP_MSIZE, OP_EXEC, OP_HOST,
            ],
        );
        let not_halted = c.not(halted);
        let active = c.and(running, not_halted);

        // ----- register file: three read ports -----
        let all_registers: Vec<Bus> = registers.iter().map(|r| extend(r, w)).collect();
        let value_n = c.select(&rn, &all_registers);
        let value_m = c.select(&rm, &all_registers);
        let value_d = c.select(&rd, &all_registers);
        let operand2 = c.mux_bus(use_imm, &value_m, &extend(&imm, w));

        // ----- the current width: the program's, or 16 for addresses -----
        let program_mask = extend(&mask, w);
        let address_mask: Bus = (0..w).map(|i| if i < ADDR_BITS { VDD } else { GND }).collect();
        let destination_is_address = rd[3];
        let alu_wide = c.or(destination_is_address, memory_op);
        let alu_mask = c.mux_bus(alu_wide, &program_mask, &address_mask);
        // one-hot: which bit is the top bit of the current width
        let top: Bus = (0..w)
            .map(|i| {
                if i + 1 < w {
                    let above = c.not(alu_mask[i + 1]);
                    c.and(alu_mask[i], above)
                } else {
                    alu_mask[i]
                }
            })
            .collect();
        let a: Bus = (0..w).map(|i| c.and(value_n[i], alu_mask[i])).collect();
        let b: Bus = (0..w).map(|i| c.and(operand2[i], alu_mask[i])).collect();

        // ----- adder: subtract by adding the inverted value plus one -----
        let reverse_sub = is(OP_RSB);
        let normal_sub = group(&mut c, &[OP_SUB, OP_SBC, OP_CMP]);
        let invert_a: Bus = (0..w).map(|i| c.and(reverse_sub, alu_mask[i])).collect();
        let invert_b: Bus = (0..w).map(|i| c.and(normal_sub, alu_mask[i])).collect();
        let add_a: Bus = (0..w).map(|i| c.xor(a[i], invert_a[i])).collect();
        let add_b: Bus = (0..w).map(|i| c.xor(b[i], invert_b[i])).collect();
        let carry_ops = group(&mut c, &[OP_ADC, OP_SBC]);
        let carried = c.and(carry_ops, flag_c);
        let plus_one = group(&mut c, &[OP_SUB, OP_CMP, OP_RSB]);
        let carry_in = c.or(carried, plus_one);
        let (sum, carries) = c.adder_carries(&add_a, &add_b, carry_in);
        let arith_c = pick(&mut c, &top, &carries);
        let sign_a = pick(&mut c, &top, &add_a);
        let sign_b = pick(&mut c, &top, &add_b);
        let sign_sum = pick(&mut c, &top, &sum);
        let inputs_differ = c.xor(sign_a, sign_b);
        let inputs_agree = c.not(inputs_differ);
        let sum_flipped = c.xor(sign_a, sign_sum);
        let arith_v = c.and(inputs_agree, sum_flipped);

        // ----- barrel shifter (one bit wider than the buses, to catch the carry) -----
        let left = is(OP_LSL);
        // (its inputs stay at zero unless a shift is running, which saves switching)
        let shift_in: Bus = a.iter().map(|&bit| c.and(bit, shifting)).collect();
        let shift_by: Bus = operand2[0..16].iter().map(|&bit| c.and(bit, shifting)).collect();
        let sign = pick(&mut c, &top, &shift_in);
        let fill = c.and(is(OP_ASR), sign);
        // for asr, copy the sign bit into everything above the current width
        let extended: Bus = (0..w)
            .map(|i| {
                let outside = c.not(alu_mask[i]);
                let ones = c.and(fill, outside);
                c.or(shift_in[i], ones)
            })
            .collect();
        // right shifts: [guard bit, value]; left shifts: the same shifter, mirrored
        let right_in: Bus = std::iter::once(GND).chain(extended.iter().copied()).collect();
        let left_in: Bus = std::iter::once(GND).chain(shift_in.iter().rev().copied()).collect();
        let mut shifted = c.mux_bus(left, &right_in, &left_in);
        let stages = (usize::BITS - w.leading_zeros()) as usize;
        for stage in 0..stages {
            let by = 1usize << stage;
            let moved: Bus = (0..=w)
                .map(|i| if i + by <= w { shifted[i + by] } else { fill })
                .collect();
            shifted = c.mux_bus(shift_by[stage], &shifted, &moved);
        }
        let too_far = c.or_all(&shift_by[stages..]);
        let flushed: Bus = vec![fill; w + 1];
        let shifted = c.mux_bus(too_far, &shifted, &flushed);
        let mirrored: Bus = shifted.iter().rev().copied().collect(); // bits 0..=w of a << n
        let right_result: Bus = shifted[1..].to_vec();
        let shift_out = c.mux_bus(left, &right_result, &mirrored[0..w]);
        let left_carry = pick(&mut c, &top, &mirrored[1..]);
        let shift_c = c.mux(left, shifted[0], left_carry);
        let shift_amount_used = c.or_all(&shift_by);

        // ----- logic unit -----
        let and_v: Bus = (0..w).map(|i| c.and(a[i], b[i])).collect();
        let or_v: Bus = (0..w).map(|i| c.or(a[i], b[i])).collect();
        let xor_v: Bus = (0..w).map(|i| c.xor(a[i], b[i])).collect();
        let not_b: Bus = (0..w).map(|i| c.not(b[i])).collect();
        let bic_v: Bus = (0..w).map(|i| c.and(a[i], not_b[i])).collect();

        let alu_raw = c.and_or(
            &[arith, shifting, and_like, is(OP_ORR), is(OP_EOR), is(OP_BIC), is(OP_MOV), is(OP_MVN)],
            &[sum.clone(), shift_out, and_v, or_v, xor_v, bic_v, b.clone(), not_b],
        );
        let alu_out: Bus = (0..w).map(|i| c.and(alu_raw[i], alu_mask[i])).collect();

        // ----- number input ports -----
        let port_lines = c.decoder_n(&operand2[0..8], ports.len());
        let wide_ports: Vec<Bus> = ports.iter().map(|p| extend(p, w)).collect();
        let port = c.and_or(&port_lines, &wide_ports);

        // ----- the external bus: the adder gives the address -----
        let bus_addr: Bus = sum[0..ADDR_BITS].iter().map(|&bit| c.and(bit, memory_op)).collect();
        // the data lines leave the chip, so only move them during a store
        let bus_out: Bus = value_d.iter().map(|&bit| c.and(bit, store_op)).collect();
        let want = [OP_LDR, OP_STR, OP_DLDR, OP_DSTR, OP_DLDRB, OP_DSTRB, OP_DSIZE, OP_MSIZE, OP_EXEC, OP_HOST, OP_INPUTS]
            .map(|code| c.and(is(code), active));

        // ----- program counter + 1 (also the return address for bl) -----
        let zeros: Bus = vec![GND; PC_BITS];
        let (pc_plus_1, _) = c.adder(&pc, &zeros, VDD);

        // ----- write-back, cut to the destination register's width -----
        let from_alu = group(
            &mut c,
            &[
                OP_MOV, OP_MVN, OP_ADD, OP_ADC, OP_SUB, OP_SBC, OP_RSB, OP_AND, OP_ORR, OP_EOR,
                OP_BIC, OP_LSL, OP_LSR, OP_ASR,
            ],
        );
        let result = c.and_or(
            &[from_alu, from_bus, is(OP_BL), is(OP_IN), input_op],
            &[alu_out.clone(), bus_in.clone(), extend(&pc_plus_1, w), port, extend(&in_byte, w)],
        );
        let result_mask = c.mux_bus(destination_is_address, &program_mask, &address_mask);
        let result: Bus = (0..w).map(|i| c.and(result[i], result_mask[i])).collect();

        let write_enable = c.and(writes, active);
        let target = c.decoder(&rd);
        for (r, word) in registers.iter().enumerate() {
            let load = c.and(write_enable, target[r]);
            for (i, &q) in word.iter().enumerate() {
                let d = c.mux(load, q, result[i]);
                // reset: everything 0, except sp starts just past the end of RAM
                let mut d = c.and(d, running);
                if r == SP as usize {
                    let top = c.and(reset, stack_top[i]);
                    d = c.or(d, top);
                }
                c.flip_flop(d, phi1, phi2, q);
            }
        }

        // ----- flags N Z C V -----
        let any_bit = c.or_all(&alu_out);
        let is_zero = c.not(any_bit);
        let negative = pick(&mut c, &top, &alu_out);
        let flag_setters = c.and(set_flags, active);
        let nz_enable = flag_setters;
        let shift_carries = c.and(shifting, shift_amount_used);
        let c_from_alu = c.or(arith, shift_carries);
        let c_by_alu = c.and(flag_setters, c_from_alu);
        let c_by_input = c.and(input_op, active);
        let c_enable = c.or(c_by_alu, c_by_input);
        let v_enable = c.and(flag_setters, arith);
        let arith_part = c.and(arith, arith_c);
        let shift_part = c.and(shifting, shift_c);
        let input_part = c.and(input_op, in_valid);
        let new_c = c.or_all(&[arith_part, shift_part, input_part]);
        for (flag, enable, value) in [
            (flag_n, nz_enable, negative),
            (flag_z, nz_enable, is_zero),
            (flag_c, c_enable, new_c),
            (flag_v, v_enable, arith_v),
        ] {
            let next = c.mux(enable, flag, value);
            let next = c.and(next, running);
            c.flip_flop(next, phi1, phi2, flag);
        }

        // ----- terminal input requests, seen by the outside world -----
        let want_getc = c.and(is(OP_GETC), active);
        let want_pollc = c.and(is(OP_POLLC), active);

        // ----- terminal output: latch the value and flip the toggle -----
        let out_enable = c.and(output_op, active);
        for i in 0..w {
            let d = c.mux(out_enable, out_reg[i], operand2[i]);
            let d = c.and(d, running);
            c.flip_flop(d, phi1, phi2, out_reg[i]);
        }
        for (q, code) in [(out_num, OP_PUTN), (out_sleep, OP_SLEEP)] {
            let d = c.mux(out_enable, q, is(code));
            let d = c.and(d, running);
            c.flip_flop(d, phi1, phi2, q);
        }
        let flipped = c.xor(out_toggle, out_enable);
        let flipped = c.and(flipped, running);
        c.flip_flop(flipped, phi1, phi2, out_toggle);

        // ----- halt -----
        let halting = c.or(halted, is(OP_HLT));
        let halt_next = c.and(halting, running);
        c.flip_flop(halt_next, phi1, phi2, halted);

        // ----- conditions, in the same order as `CONDITIONS` in the assembler -----
        let not_z = c.not(flag_z);
        let not_c = c.not(flag_c);
        let not_n = c.not(flag_n);
        let not_v = c.not(flag_v);
        let hi = c.and(flag_c, not_z);
        let ls = c.not(hi);
        let lt = c.xor(flag_n, flag_v);
        let ge = c.not(lt);
        let gt = c.and(ge, not_z);
        let le = c.not(gt);
        let conditions = [
            flag_z, not_z, flag_c, not_c, flag_n, not_n, flag_v, not_v, hi, ls, ge, lt, gt, le, VDD,
        ];
        let condition_lines = c.decoder_n(&rd, conditions.len());
        let condition = pick(&mut c, &condition_lines, &conditions);

        // ----- next program counter -----
        let branch = c.and(is(OP_B), condition);
        let n_nonzero = c.or_all(&value_n);
        let n_zero = c.not(n_nonzero);
        let cbz = c.and(is(OP_CBZ), n_zero);
        let cbnz = c.and(is(OP_CBNZ), n_nonzero);
        let take_jump = c.or_all(&[branch, is(OP_BL), is(OP_BX), cbz, cbnz]);
        let destination = c.mux_bus(is(OP_BX), &imm[0..PC_BITS], &value_m[0..PC_BITS]);
        let jumped = c.mux_bus(take_jump, &pc_plus_1, &destination);
        let held = c.mux_bus(halting, &jumped, &pc);
        for i in 0..PC_BITS {
            let d = c.and(held[i], running);
            c.flip_flop(d, phi1, phi2, pc[i]);
        }

        c.power_on();

        let mut cpu = Cpu {
            circuit: c,
            bits,
            phi1,
            phi2,
            reset,
            prog_write,
            prog_addr,
            prog_data,
            stack_top,
            bus_in,
            bus_addr,
            bus_out,
            value_n,
            operand2,
            want,
            mask,
            ports,
            in_byte,
            in_valid,
            want_getc,
            want_pollc,
            pc,
            registers,
            flags,
            halted,
            out_reg,
            out_num,
            out_sleep,
            out_toggle,
            words: Vec::new(),
            data: Vec::new(),
            raw: false,
            pending_inputs: Vec::new(),
            ram: Ram::new(MIN_RAM, word_bytes(bits)),
            disk: None,
        };
        // fill program memory with `hlt`
        cpu.words = vec![u32::MAX; PROGRAM_WORDS];
        for address in 0..PROGRAM_WORDS {
            cpu.write_word(address, HLT_WORD);
        }
        cpu
    }

    fn clock(&mut self) {
        self.circuit.set(self.phi1, true);
        self.circuit.set(self.phi1, false);
        self.circuit.set(self.phi2, true);
        self.circuit.set(self.phi2, false);
    }

    fn drive(circuit: &mut Circuit, pins: &[Node], value: u128) {
        for (i, &pin) in pins.iter().enumerate() {
            circuit.set(pin, i < 128 && value >> i & 1 == 1);
        }
    }

    fn read_bus(&self, bus: &[Node]) -> u128 {
        bus.iter()
            .enumerate()
            .fold(0, |acc, (i, &n)| acc | (self.circuit.read(n) as u128) << i)
    }

    pub fn port_count(&self) -> usize {
        self.ports.len()
    }

    pub fn pc(&self) -> u16 {
        self.read_bus(&self.pc) as u16
    }

    pub fn registers(&self) -> [u128; REGISTERS] {
        std::array::from_fn(|r| self.read_bus(&self.registers[r]))
    }

    /// The flags N, Z, C, V.
    pub fn flags(&self) -> [bool; 4] {
        self.flags.map(|f| self.circuit.read(f))
    }

    fn write_word(&mut self, address: usize, word: u32) {
        if self.words[address] == word {
            return;
        }
        self.words[address] = word;
        Self::drive(&mut self.circuit, &self.prog_addr, address as u128);
        Self::drive(&mut self.circuit, &self.prog_data, word as u128);
        self.circuit.set(self.prog_write, true);
        self.circuit.set(self.prog_write, false);
    }

    /// Replace the RAM with one of `bytes` bytes.
    pub fn set_ram(&mut self, bytes: u64) {
        self.ram = Ram::new(bytes, word_bytes(self.bits));
    }

    /// Can this program run on this machine?
    pub fn check(&self, program: &Program) -> Result<(), String> {
        if program.bits > self.bits {
            return Err(format!("this program needs a CPU of at least {} bits", program.bits));
        }
        if program.ram > self.ram.bytes() {
            return Err(format!(
                "this program needs {} of RAM, but only {} is installed",
                size_text(program.ram),
                size_text(self.ram.bytes())
            ));
        }
        if program.data.len() as u64 > self.ram.words() {
            return Err(format!(
                "data memory: the program's data needs {} words but RAM holds {}",
                program.data.len(),
                self.ram.words()
            ));
        }
        Ok(())
    }

    /// Put a program into the machine: its width, code and initial data.
    pub fn load(&mut self, program: &Program) {
        assert!(program.bits <= self.bits, "program is too wide for this CPU");
        assert!(program.words.len() <= PROGRAM_WORDS, "program too long");
        Self::drive(&mut self.circuit, &self.mask, max_value(program.bits));
        for address in 0..PROGRAM_WORDS {
            let word = program.words.get(address).copied().unwrap_or(HLT_WORD);
            self.write_word(address, word);
        }
        self.data = program.data.clone();
        self.raw = program.raw;
    }

    /// Reset the CPU, fill data memory, set the input ports (missing ones read
    /// 0) and clock until it halts, `limit` cycles pass or the user interrupts.
    /// `before_cycle` is called before each instruction.
    pub fn run(
        &mut self,
        inputs: &[u128],
        limit: Option<u64>,
        io: &mut dyn Io,
        mut before_cycle: impl FnMut(&Cpu),
    ) -> Run {
        self.execute(inputs, limit, io, &mut before_cycle, 0)
    }

    fn execute(
        &mut self,
        inputs: &[u128],
        limit: Option<u64>,
        io: &mut dyn Io,
        before_cycle: &mut dyn FnMut(&Cpu),
        depth: usize,
    ) -> Run {
        for (port, pins) in self.ports.iter().enumerate() {
            let value = inputs.get(port).copied().unwrap_or(0);
            Self::drive(&mut self.circuit, pins, value);
        }
        self.ram.clear();
        for (address, &value) in self.data.iter().enumerate() {
            if value != 0 {
                self.ram.write(address as u64, value);
            }
        }
        Self::drive(&mut self.circuit, &self.stack_top, self.ram.words() as u128);

        self.circuit.set(self.reset, true);
        self.clock(); // clears registers
        self.circuit.set(self.reset, false);

        let events_before = self.circuit.switch_events;
        let mut last_toggle = self.circuit.read(self.out_toggle);
        let mut cycles = 0u64;
        while !self.circuit.read(self.halted)
            && limit.map_or(true, |l| cycles < l)
            && !io.interrupted()
        {
            before_cycle(self);
            let wait = self.circuit.read(self.want_getc);
            if wait || self.circuit.read(self.want_pollc) {
                let byte = io.getc(wait);
                Self::drive(&mut self.circuit, &self.in_byte, byte.unwrap_or(0) as u128);
                self.circuit.set(self.in_valid, byte.is_some());
            }
            self.service_bus(limit, io, depth);
            self.clock();
            cycles += 1;
            let toggle = self.circuit.read(self.out_toggle);
            if toggle != last_toggle {
                last_toggle = toggle;
                let value = self.read_bus(&self.out_reg);
                if self.circuit.read(self.out_num) {
                    io.putn(value);
                } else if self.circuit.read(self.out_sleep) {
                    io.sleep(value as u16);
                } else {
                    io.putc(value as u8);
                }
            }
        }

        let [negative, zero, carry, overflow] = self.flags();
        Run {
            halted: self.circuit.read(self.halted),
            cycles,
            switch_events: self.circuit.switch_events - events_before,
            registers: self.registers(),
            negative,
            zero,
            carry,
            overflow,
        }
    }

    /// Answer whatever the current instruction is asking of the outside world.
    fn service_bus(&mut self, limit: Option<u64>, io: &mut dyn Io, depth: usize) {
        let Some(request) = self.want.iter().position(|&n| self.circuit.read(n)) else {
            return;
        };
        let address = self.read_bus(&self.bus_addr) as u64;
        let value = self.read_bus(&self.bus_out);
        // in the same order as the `want` wires
        let answer = match request {
            0 => Some(self.ram.read(address)),
            1 => {
                self.ram.write(address, value);
                None
            }
            2 | 4 => {
                let mut bytes = [0u8; 4];
                let n = if request == 2 { 4 } else { 1 };
                if let Some(disk) = &mut self.disk {
                    disk.read(address, &mut bytes[..n]);
                }
                Some(u32::from_le_bytes(bytes) as u128)
            }
            3 | 5 => {
                let n = if request == 3 { 4 } else { 1 };
                if let Some(disk) = &mut self.disk {
                    disk.write(address, &(value as u32).to_le_bytes()[..n]);
                }
                None
            }
            6 => Some(self.disk.as_ref().map_or(0, |d| d.size()) as u128),
            7 => Some(self.ram.bytes() as u128),
            8 => {
                let start = self.read_bus(&self.value_n) as u64;
                let length = self.read_bus(&self.operand2) as u64;
                Some(self.exec(start, length, limit, io, depth))
            }
            9 => {
                let block = self.read_bus(&self.value_n) as u64;
                Some(self.copy_host(block, io))
            }
            _ => {
                let block = self.read_bus(&self.value_n) as u64;
                self.pending_inputs = self.read_inputs(block);
                None
            }
        };
        if let Some(answer) = answer {
            Self::drive(&mut self.circuit, &self.bus_in, answer);
        }
    }

    /// The `exec` instruction: assemble the source text stored on disk, run it,
    /// then put the chip back as it was. Returns 0 if it ran, 1 if it could not
    /// be started and 2 if the user stopped it.
    fn exec(&mut self, start: u64, length: u64, limit: Option<u64>, io: &mut dyn Io, depth: usize) -> u128 {
        // the numbers for the program's `in` ports; taken, so they serve one exec only
        let inputs = std::mem::take(&mut self.pending_inputs);
        let program = match self.assemble_from_disk(start, length, depth) {
            Ok(program) => program,
            Err(message) => {
                report(io, &message);
                return 1;
            }
        };
        // the program runs on this chip if it is wide enough, else on one of its own width
        let chip_bits = if program.bits <= self.bits { self.bits } else { program.bits };
        if let Err(message) = check_inputs(&inputs, chip_bits) {
            report(io, &message);
            return 1;
        }
        // a program wider than this chip runs on a chip of its own width, which
        // borrows the disk for the length of the run
        let outcome = if program.bits <= self.bits {
            self.run_program(&program, &inputs, limit, io, depth)
        } else {
            let mut chip = Cpu::new(program.bits);
            chip.disk = self.disk.take();
            let outcome = chip.run_program(&program, &inputs, limit, io, depth);
            self.disk = chip.disk.take();
            outcome
        };
        match outcome {
            Ok(true) => 2,
            Ok(false) => 0,
            Err(message) => {
                report(io, &message);
                1
            }
        }
    }

    /// Run `program` on this chip, with the RAM it asks for. The chip and its
    /// RAM are put back afterwards. Returns whether the user stopped the run.
    fn run_program(
        &mut self,
        program: &Program,
        inputs: &[u128],
        limit: Option<u64>,
        io: &mut dyn Io,
        depth: usize,
    ) -> Result<bool, String> {
        let ram_bytes = program.ram.max(MIN_RAM);
        if ram_bytes > max_ram() {
            return Err(format!("this program needs more than {} of RAM", size_text(max_ram())));
        }
        let fresh = Ram::new(ram_bytes, word_bytes(self.bits));
        if program.data.len() as u64 > fresh.words() {
            return Err(format!(
                "data memory: the program's data needs {} words but RAM holds {}",
                program.data.len(),
                fresh.words()
            ));
        }

        // set the caller aside: the whole chip, and its RAM
        let chip = self.circuit.snapshot();
        let words = self.words.clone();
        let data = std::mem::take(&mut self.data);
        let raw = self.raw;
        let ram = std::mem::replace(&mut self.ram, fresh);

        self.load(program);
        io.set_raw(program.raw);
        self.execute(inputs, limit, io, &mut |_| {}, depth + 1);
        let stopped = io.interrupted();
        io.clear_interrupt();
        io.set_raw(raw);
        io.fresh_line();

        self.circuit.restore(chip);
        self.words = words;
        self.data = data;
        self.raw = raw;
        self.ram = ram;
        Ok(stopped)
    }

    /// The numbers the `inputs` instruction left in RAM at `block`: a count,
    /// then the numbers, one per word.
    fn read_inputs(&self, block: u64) -> Vec<u128> {
        let count = self.ram.read(block).min(1 << 16) as u64;
        (0..count).map(|i| self.ram.read(block + 1 + i)).collect()
    }

    /// The `host` instruction: copy between the disk and a file on the host.
    /// Returns 0 if it worked, otherwise 1 (and the reason is printed).
    fn copy_host(&mut self, block: u64, io: &mut dyn Io) -> u128 {
        match host::run(&mut self.ram, self.disk.as_mut(), block) {
            Ok(()) => 0,
            Err(message) => {
                report(io, &message);
                1
            }
        }
    }

    fn assemble_from_disk(&mut self, start: u64, length: u64, depth: usize) -> Result<Program, String> {
        if depth >= MAX_DEPTH {
            return Err("too many programs inside one another".into());
        }
        if length > MAX_SOURCE {
            return Err("source file is too large".into());
        }
        let disk = self.disk.as_mut().ok_or("there is no disk")?;
        let mut source = vec![0; length as usize];
        disk.read(start, &mut source);
        let text = String::from_utf8_lossy(&source);
        // the program's own `.bits` says which chip it needs
        let width = required_bits(&text).unwrap_or(self.bits);
        assemble(&text, width)
    }
}