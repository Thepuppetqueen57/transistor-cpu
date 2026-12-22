//! A programmable 1 to 128 bit CPU, wired entirely out of transistors.
//!
//! One instruction runs per clock cycle:
//!   PC -> program memory -> decoder -> registers -> ALU/memory -> write back
//!
//! There are two kinds of register. r0-r7 are data registers, as wide as the
//! CPU. a0-a5, sp and lr are address registers, always 16 bits, so even a
//! 1-bit CPU can point at memory, call subroutines and handle characters.
//!
//! A program says how many bits it was written for. The `mask` pins carry
//! that width into the chip, which then does data arithmetic, flags and
//! write-back at exactly that width, however wide the CPU really is.

use crate::asm::*;
use crate::gates::Bus;
use crate::sim::{Circuit, Node, GND, VDD};

pub const MAX_BITS: usize = 128;
pub const REGISTERS: usize = 16;
const ADDR_BITS: usize = 16;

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
    // data memory loader pins
    data_select: Node,
    data_write: Node,
    data_addr: Bus,
    data_value: Bus,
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
        let data_select = c.input();
        let data_write = c.input();
        let data_addr = c.inputs(RAM_BITS);
        let data_value = c.inputs(w);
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
        let memory_op = group(&mut c, &[OP_LDR, OP_STR]);
        let adding = group(&mut c, &[OP_ADD, OP_ADC, OP_CMN, OP_LDR, OP_STR]);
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
                OP_BIC, OP_LSL, OP_LSR, OP_ASR, OP_LDR, OP_BL, OP_IN, OP_GETC, OP_POLLC,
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
        let shift_by: Bus = operand2[0..ADDR_BITS].iter().map(|&bit| c.and(bit, shifting)).collect();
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

        // ----- data memory, addressed by the adder (or the loader) -----
        let used_address: Bus = sum[0..RAM_BITS].iter().map(|&bit| c.and(bit, memory_op)).collect();
        let address = c.mux_bus(data_select, &used_address, &data_addr);
        let ram_lines = c.decoder(&address);
        let store = c.and(is(OP_STR), active);
        let store_pulse = c.and(store, phi1);
        let write_pulse = c.or(store_pulse, data_write);
        // reset clears every word, unless the loader is busy filling memory
        let not_loading = c.not(data_select);
        let clearing = c.and(reset, not_loading);
        let clear_pulse = c.and(clearing, phi1);
        let ram_write: Vec<Node> = ram_lines
            .iter()
            .map(|&line| {
                let write = c.and(write_pulse, line);
                c.or(write, clear_pulse)
            })
            .collect();
        // the data lines reach every word, so only move them during a `str`
        let stored: Bus = value_d.iter().map(|&bit| c.and(bit, store)).collect();
        let ram_data = c.mux_bus(data_select, &stored, &data_value);
        let ram_cells = c.memory(&ram_write, &ram_data);
        let mem_value = c.and_or(&ram_lines, &ram_cells);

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
            &[from_alu, is(OP_LDR), is(OP_BL), is(OP_IN), input_op],
            &[alu_out.clone(), mem_value, extend(&pc_plus_1, w), port, extend(&in_byte, w)],
        );
        let result_mask = c.mux_bus(destination_is_address, &program_mask, &address_mask);
        let result: Bus = (0..w).map(|i| c.and(result[i], result_mask[i])).collect();

        let write_enable = c.and(writes, active);
        let target = c.decoder(&rd);
        for (r, word) in registers.iter().enumerate() {
            let load = c.and(write_enable, target[r]);
            for (i, &q) in word.iter().enumerate() {
                let d = c.mux(load, q, result[i]);
                // reset: everything 0, except sp starts just past the end of memory
                let d = if r == SP as usize && i == RAM_BITS {
                    c.or(d, reset)
                } else {
                    c.and(d, running)
                };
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
            data_select,
            data_write,
            data_addr,
            data_value,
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
        for (port, pins) in self.ports.iter().enumerate() {
            let value = inputs.get(port).copied().unwrap_or(0);
            Self::drive(&mut self.circuit, pins, value);
        }

        self.circuit.set(self.reset, true);
        self.clock(); // clears registers and memory
        self.circuit.set(self.data_select, true);
        for (address, &value) in self.data.iter().enumerate() {
            if value != 0 {
                Self::drive(&mut self.circuit, &self.data_addr, address as u128);
                Self::drive(&mut self.circuit, &self.data_value, value);
                self.circuit.set(self.data_write, true);
                self.circuit.set(self.data_write, false);
            }
        }
        self.circuit.set(self.data_select, false);
        // keep memory from being cleared again while reset is released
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
}