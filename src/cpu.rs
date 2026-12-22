//! A programmable 1 to 128 bit CPU, wired entirely out of transistors.
//!
//! One instruction runs per clock cycle:
//!   PC -> program memory -> decoder -> registers -> ALU/memory -> write back
//!
//! Besides the eight N-bit registers there are two small 8-bit index
//! registers, X and Y, whose size does not depend on N. X points into data
//! memory and Y counts loops, so even a 1-bit CPU can walk through a long
//! number stored as many N-bit chunks.

use crate::asm::*;
use crate::gates::Bus;
use crate::sim::{Circuit, Node, GND, VDD};

pub const MAX_BITS: usize = 128;
pub const REGISTERS: usize = 8;
const INDEX_BITS: usize = 8;

/// How many `bits`-wide chunks the calculator may need for one operand:
/// enough for 128 bits, but never more than 60 so memory stays addressable.
pub fn max_chunks(bits: usize) -> usize {
    128usize.div_ceil(bits).min(60)
}

/// Number of input ports. Operand A, operand B and the operation need
/// 2 * chunks + 2; there are never fewer than 4.
pub fn port_count(bits: usize) -> usize {
    2 * max_chunks(bits) + 2
}

/// Data memory size in words.
pub fn ram_words(bits: usize) -> usize {
    (4 * max_chunks(bits) + 1).max(16)
}

pub struct Cpu {
    pub circuit: Circuit,
    /// Width of the registers, ALU, data memory and number inputs.
    pub bits: usize,
    phi1: Node,
    phi2: Node,
    reset: Node,
    // program loader pins
    prog_write: Node,
    prog_addr: Bus,
    prog_data: Bus,
    ports: Vec<Bus>,
    // wires we look at from outside
    pc: Bus,
    registers: Vec<Bus>,
    x: Bus,
    y: Bus,
    flag_z: Node,
    flag_c: Node,
    halted: Node,
    out_reg: Bus,
    out_toggle: Node,
    /// What program memory currently holds (so identical loads can be skipped).
    loaded: Option<Vec<u16>>,
}

/// What happened during one run.
pub struct Run {
    /// Every value the program sent with `out`, in order.
    pub outputs: Vec<u128>,
    pub halted: bool,
    pub cycles: u32,
    pub switch_events: u64,
    pub registers: [u128; REGISTERS],
    pub zero: bool,
    pub carry: bool,
}

impl Cpu {
    pub fn new(bits: usize) -> Self {
        assert!((1..=MAX_BITS).contains(&bits), "bits must be 1 to {MAX_BITS}");
        let mut c = Circuit::new();

        // ----- pins -----
        let phi1 = c.input();
        let phi2 = c.input();
        let reset = c.input();
        let prog_write = c.input();
        let prog_addr = c.inputs(PC_BITS);
        let prog_data = c.inputs(16);
        let ports: Vec<Bus> = (0..port_count(bits)).map(|_| c.inputs(bits)).collect();
        let running = c.not(reset);

        // ----- state (outputs first, so logic can read them) -----
        let pc = c.wires(PC_BITS);
        let registers: Vec<Bus> = (0..REGISTERS).map(|_| c.wires(bits)).collect();
        let x = c.wires(INDEX_BITS);
        let y = c.wires(INDEX_BITS);
        let flag_z = c.node();
        let flag_c = c.node();
        let halted = c.node();
        let out_reg = c.wires(bits);
        let out_toggle = c.node();

        // ----- program memory: written by the loader pins, read by the PC -----
        let load_lines = c.decoder(&prog_addr);
        let prog_write_lines: Vec<Node> = load_lines.iter().map(|&l| c.and(prog_write, l)).collect();
        let program_words = c.memory(&prog_write_lines, &prog_data);
        let fetch_lines = c.decoder(&pc);
        let instruction = c.and_or(&fetch_lines, &program_words);
        let imm: Bus = instruction[0..8].to_vec();
        let rs: Bus = instruction[5..8].to_vec();
        let rd: Bus = instruction[8..11].to_vec();
        let opcode: Bus = instruction[11..16].to_vec();

        // ----- decode -----
        let op = c.decoder(&opcode);
        let is = |code: u16| op[code as usize];
        let group = |c: &mut Circuit, codes: &[u16]| -> Node {
            let nodes: Vec<Node> = codes.iter().map(|&k| is(k)).collect();
            c.or_all(&nodes)
        };
        let add_like = group(&mut c, &[OP_ADD, OP_ADC, OP_ADDI]);
        let sub_like = group(&mut c, &[OP_SUB, OP_SBC, OP_CMP, OP_SUBI, OP_CMPI]);
        let arith = c.or(add_like, sub_like);
        let logic = group(&mut c, &[OP_AND, OP_OR, OP_XOR, OP_NOT]);
        let shr = is(OP_SHR);
        let alu_any = c.or_all(&[arith, logic, shr]);
        let uses_imm = group(&mut c, &[OP_ADDI, OP_SUBI, OP_CMPI]);
        let alu_writes = group(
            &mut c,
            &[OP_ADD, OP_ADC, OP_SUB, OP_SBC, OP_AND, OP_OR, OP_XOR, OP_NOT, OP_SHR, OP_ADDI, OP_SUBI],
        );
        let other_writes = group(&mut c, &[OP_MOV, OP_LDI, OP_IN, OP_LD]);
        let writes = c.or(alu_writes, other_writes);
        let not_halted = c.not(halted);
        let active = c.and(running, not_halted);
        let write_enable = c.and(writes, active);

        // ----- register file read -----
        let value_d = c.select(&rd, &registers);
        let value_s = c.select(&rs, &registers);

        // ----- index registers X and Y -----
        // X + imm is both the memory address and the result of `addx`
        let (x_plus_imm, _) = c.adder(&x, &imm, GND);
        let x_data = c.mux_bus(is(OP_LDX), &x_plus_imm, &imm);
        let x_changes = c.or(is(OP_LDX), is(OP_ADDX));
        let x_write = c.and(x_changes, active);
        for i in 0..INDEX_BITS {
            let d = c.mux(x_write, x[i], x_data[i]);
            let d = c.and(d, running);
            c.flip_flop(d, phi1, phi2, x[i]);
        }
        let x_diff: Bus = (0..INDEX_BITS).map(|i| c.xor(x[i], imm[i])).collect();
        let x_differs = c.or_all(&x_diff);
        let x_equals_imm = c.not(x_differs);

        let all_ones: Bus = vec![VDD; INDEX_BITS];
        let (y_minus_1, _) = c.adder(&y, &all_ones, GND);
        let y_not_zero = c.or_all(&y_minus_1);
        let y_data = c.mux_bus(is(OP_LDY), &y_minus_1, &imm);
        let y_changes = c.or(is(OP_LDY), is(OP_DJNZ));
        let y_write = c.and(y_changes, active);
        for i in 0..INDEX_BITS {
            let d = c.mux(y_write, y[i], y_data[i]);
            let d = c.and(d, running);
            c.flip_flop(d, phi1, phi2, y[i]);
        }

        // ----- ALU -----
        let imm_wide: Bus = (0..bits).map(|i| if i < 8 { imm[i] } else { GND }).collect();
        let operand_raw = c.mux_bus(uses_imm, &value_s, &imm_wide);
        // subtract by adding the inverted operand plus one
        let operand: Bus = operand_raw.iter().map(|&b| c.xor(b, sub_like)).collect();
        let adc_in = c.and(is(OP_ADC), flag_c);
        let not_c = c.not(flag_c);
        let sbc_in = c.and(is(OP_SBC), not_c);
        let plus_one = group(&mut c, &[OP_SUB, OP_CMP, OP_SUBI, OP_CMPI]);
        let carry_in = c.or_all(&[adc_in, sbc_in, plus_one]);
        let (sum, carry_out) = c.adder(&value_d, &operand, carry_in);
        // when subtracting, C means "borrow"
        let arith_carry = c.xor(carry_out, sub_like);

        let and_v: Bus = (0..bits).map(|i| c.and(value_d[i], value_s[i])).collect();
        let or_v: Bus = (0..bits).map(|i| c.or(value_d[i], value_s[i])).collect();
        let xor_v: Bus = (0..bits).map(|i| c.xor(value_d[i], value_s[i])).collect();
        let not_v: Bus = (0..bits).map(|i| c.not(value_d[i])).collect();
        let shr_v: Bus = (0..bits)
            .map(|i| if i + 1 < bits { value_d[i + 1] } else { GND })
            .collect();
        let alu_out = c.and_or(
            &[arith, is(OP_AND), is(OP_OR), is(OP_XOR), is(OP_NOT), shr],
            &[sum, and_v, or_v, xor_v, not_v, shr_v],
        );

        // ----- flags: Z from the ALU result (or from `cmpx`);
        //       C = borrow/carry, shifted-out bit, or 0 (never touched by X/Y ops) -----
        let any_bit = c.or_all(&alu_out);
        let alu_zero = c.not(any_bit);
        let new_z = c.mux(is(OP_CMPX), alu_zero, x_equals_imm);
        let arith_c = c.and(arith, arith_carry);
        let shr_c = c.and(shr, value_d[0]);
        let new_c = c.or(arith_c, shr_c);
        let z_sources = c.or(alu_any, is(OP_CMPX));
        let z_enable = c.and(z_sources, active);
        let c_enable = c.and(alu_any, active);

        // ----- input ports: number = imm (or X + imm when imm bit 7 is set) -----
        let indexed = imm[7];
        let x_masked: Bus = x.iter().map(|&b| c.and(b, indexed)).collect();
        let port_offset: Bus = (0..INDEX_BITS).map(|i| if i < 7 { imm[i] } else { GND }).collect();
        let (port_number, _) = c.adder(&x_masked, &port_offset, GND);
        let port_lines = c.decoder_n(&port_number, ports.len());
        let port = c.and_or(&port_lines, &ports);

        // ----- data memory at address X + imm -----
        let ram_lines = c.decoder_n(&x_plus_imm, ram_words(bits));
        // Writes happen while phi1 is high: registers only change on phi2,
        // so address and data are steady. Reset also clears every word.
        let store = c.and(is(OP_ST), active);
        let store_pulse = c.and(store, phi1);
        let reset_pulse = c.and(reset, phi1);
        let ram_write: Vec<Node> = ram_lines
            .iter()
            .map(|&line| {
                let w = c.and(store_pulse, line);
                c.or(w, reset_pulse)
            })
            .collect();
        let ram_data: Bus = value_d.iter().map(|&b| c.and(b, running)).collect();
        let ram_cells = c.memory(&ram_write, &ram_data);
        let mem_value = c.and_or(&ram_lines, &ram_cells);

        // ----- write-back -----
        let result = c.and_or(
            &[alu_writes, is(OP_MOV), is(OP_LDI), is(OP_IN), is(OP_LD)],
            &[alu_out.clone(), value_s.clone(), imm_wide, port, mem_value],
        );
        let target = c.decoder(&rd);
        for (r, word) in registers.iter().enumerate() {
            let load = c.and(write_enable, target[r]);
            for (i, &q) in word.iter().enumerate() {
                let d = c.mux(load, q, result[i]);
                let d = c.and(d, running);
                c.flip_flop(d, phi1, phi2, q);
            }
        }

        // ----- flags -----
        let z_next = c.mux(z_enable, flag_z, new_z);
        let z_next = c.and(z_next, running);
        c.flip_flop(z_next, phi1, phi2, flag_z);
        let c_next = c.mux(c_enable, flag_c, new_c);
        let c_next = c.and(c_next, running);
        c.flip_flop(c_next, phi1, phi2, flag_c);

        // ----- output register; the toggle flips each time `out` runs -----
        let out_enable = c.and(is(OP_OUT), active);
        for i in 0..bits {
            let d = c.mux(out_enable, out_reg[i], value_d[i]);
            let d = c.and(d, running);
            c.flip_flop(d, phi1, phi2, out_reg[i]);
        }
        let flipped = c.xor(out_toggle, out_enable);
        let flipped = c.and(flipped, running);
        c.flip_flop(flipped, phi1, phi2, out_toggle);

        // ----- halt -----
        let halting = c.or(halted, is(OP_HLT));
        let halt_next = c.and(halting, running);
        c.flip_flop(halt_next, phi1, phi2, halted);

        // ----- next program counter -----
        let flag_not_z = c.not(flag_z);
        let jz = c.and(is(OP_JZ), flag_z);
        let jnz = c.and(is(OP_JNZ), flag_not_z);
        let jc = c.and(is(OP_JC), flag_c);
        let jnc = c.and(is(OP_JNC), not_c);
        let above = c.and(not_c, flag_not_z);
        let ja = c.and(is(OP_JA), above);
        let below_or_equal = c.or(flag_c, flag_z);
        let jbe = c.and(is(OP_JBE), below_or_equal);
        let djnz = c.and(is(OP_DJNZ), y_not_zero);
        let take_jump = c.or_all(&[is(OP_JMP), jz, jnz, jc, jnc, ja, jbe, djnz]);

        let zeros: Bus = vec![GND; PC_BITS];
        let (pc_plus_1, _) = c.adder(&pc, &zeros, VDD);
        let jumped = c.mux_bus(take_jump, &pc_plus_1, &imm[0..PC_BITS]);
        let held = c.mux_bus(halting, &jumped, &pc);
        for i in 0..PC_BITS {
            let d = c.and(held[i], running);
            c.flip_flop(d, phi1, phi2, pc[i]);
        }

        c.power_on();

        Cpu {
            circuit: c,
            bits,
            phi1,
            phi2,
            reset,
            prog_write,
            prog_addr,
            prog_data,
            ports,
            pc,
            registers,
            x,
            y,
            flag_z,
            flag_c,
            halted,
            out_reg,
            out_toggle,
            loaded: None,
        }
    }

    fn clock(&mut self) {
        self.circuit.set(self.phi1, true);
        self.circuit.set(self.phi1, false);
        self.circuit.set(self.phi2, true);
        self.circuit.set(self.phi2, false);
    }

    fn drive(circuit: &mut Circuit, pins: &[Node], value: u128) {
        for (i, &pin) in pins.iter().enumerate() {
            circuit.set(pin, value >> i & 1 == 1);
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

    pub fn index_x(&self) -> u16 {
        self.read_bus(&self.x) as u16
    }

    pub fn index_y(&self) -> u16 {
        self.read_bus(&self.y) as u16
    }

    pub fn registers(&self) -> [u128; REGISTERS] {
        std::array::from_fn(|r| self.read_bus(&self.registers[r]))
    }

    pub fn zero(&self) -> bool {
        self.circuit.read(self.flag_z)
    }

    pub fn carry(&self) -> bool {
        self.circuit.read(self.flag_c)
    }

    /// Write a program into program memory through the loader pins.
    /// Unused words are filled with `hlt`.
    pub fn load(&mut self, words: &[u16]) {
        assert!(words.len() <= PROGRAM_WORDS, "program too long");
        let mut padded = words.to_vec();
        padded.resize(PROGRAM_WORDS, HLT_WORD);
        if self.loaded.as_ref() == Some(&padded) {
            return; // memory already holds exactly this program
        }
        self.loaded = Some(padded);
        for address in 0..PROGRAM_WORDS {
            let word = words.get(address).copied().unwrap_or(HLT_WORD);
            Self::drive(&mut self.circuit, &self.prog_addr, address as u128);
            Self::drive(&mut self.circuit, &self.prog_data, word as u128);
            self.circuit.set(self.prog_write, true);
            self.circuit.set(self.prog_write, false);
        }
    }

    /// Set the input ports (missing ones read 0), reset the CPU and clock it
    /// until it halts (or `max_cycles` pass). `before_cycle` is called before
    /// each instruction.
    pub fn run(
        &mut self,
        inputs: &[u128],
        max_cycles: u32,
        mut before_cycle: impl FnMut(&Cpu),
    ) -> Run {
        for (port, pins) in self.ports.iter().enumerate() {
            let value = inputs.get(port).copied().unwrap_or(0);
            Self::drive(&mut self.circuit, pins, value);
        }

        self.circuit.set(self.reset, true);
        self.clock();
        self.circuit.set(self.reset, false);

        let events_before = self.circuit.switch_events;
        let mut outputs = Vec::new();
        let mut last_toggle = self.circuit.read(self.out_toggle);
        let mut cycles = 0;
        while !self.circuit.read(self.halted) && cycles < max_cycles {
            before_cycle(self);
            self.clock();
            cycles += 1;
            let toggle = self.circuit.read(self.out_toggle);
            if toggle != last_toggle {
                last_toggle = toggle;
                outputs.push(self.read_bus(&self.out_reg));
            }
        }

        Run {
            outputs,
            halted: self.circuit.read(self.halted),
            cycles,
            switch_events: self.circuit.switch_events - events_before,
            registers: self.registers(),
            zero: self.zero(),
            carry: self.carry(),
        }
    }
}
