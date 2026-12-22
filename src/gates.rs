//! Standard CMOS building blocks. Every function here solders individual
//! transistors into the circuit; none of them computes anything in Rust.

use crate::sim::{Circuit, Node, GND, VDD};

/// A bundle of wires, least significant bit first.
pub type Bus = Vec<Node>;

impl Circuit {
    // ----- primitive gates (the only places transistors are placed) -----

    /// Inverter: 2 transistors. Drives an existing wire.
    pub fn not_into(&mut self, a: Node, out: Node) {
        self.pmos(a, VDD, out);
        self.nmos(a, out, GND);
    }

    /// NAND: 4 transistors. Drives an existing wire.
    pub fn nand_into(&mut self, a: Node, b: Node, out: Node) {
        let mid = self.node();
        // pull-up network: two PMOS in parallel
        self.pmos(a, VDD, out);
        self.pmos(b, VDD, out);
        // pull-down network: two NMOS in series
        self.nmos(a, out, mid);
        self.nmos(b, mid, GND);
    }

    /// NOR: 4 transistors.
    pub fn nor(&mut self, a: Node, b: Node) -> Node {
        let out = self.node();
        let mid = self.node();
        // pull-up network: two PMOS in series
        self.pmos(a, VDD, mid);
        self.pmos(b, mid, out);
        // pull-down network: two NMOS in parallel
        self.nmos(a, out, GND);
        self.nmos(b, out, GND);
        out
    }

    pub fn not(&mut self, a: Node) -> Node {
        let out = self.node();
        self.not_into(a, out);
        out
    }

    pub fn nand(&mut self, a: Node, b: Node) -> Node {
        let out = self.node();
        self.nand_into(a, b, out);
        out
    }

    // ----- composite gates -----

    pub fn and(&mut self, a: Node, b: Node) -> Node {
        let n = self.nand(a, b);
        self.not(n)
    }

    pub fn or(&mut self, a: Node, b: Node) -> Node {
        let n = self.nor(a, b);
        self.not(n)
    }

    pub fn xor(&mut self, a: Node, b: Node) -> Node {
        let n = self.nand(a, b);
        let x = self.nand(a, n);
        let y = self.nand(b, n);
        self.nand(x, y)
    }

    /// Balanced tree of AND gates.
    pub fn and_all(&mut self, xs: &[Node]) -> Node {
        match xs.len() {
            0 => VDD,
            1 => xs[0],
            n => {
                let l = self.and_all(&xs[..n / 2]);
                let r = self.and_all(&xs[n / 2..]);
                self.and(l, r)
            }
        }
    }

    /// Balanced tree of OR gates.
    pub fn or_all(&mut self, xs: &[Node]) -> Node {
        match xs.len() {
            0 => GND,
            1 => xs[0],
            n => {
                let l = self.or_all(&xs[..n / 2]);
                let r = self.or_all(&xs[n / 2..]);
                self.or(l, r)
            }
        }
    }

    // ----- multiplexers and decoders -----

    /// `sel ? when1 : when0`
    pub fn mux(&mut self, sel: Node, when0: Node, when1: Node) -> Node {
        let nsel = self.not(sel);
        let x = self.nand(when0, nsel);
        let y = self.nand(when1, sel);
        self.nand(x, y)
    }

    pub fn mux_bus(&mut self, sel: Node, when0: &[Node], when1: &[Node]) -> Bus {
        assert_eq!(when0.len(), when1.len());
        (0..when0.len())
            .map(|i| self.mux(sel, when0[i], when1[i]))
            .collect()
    }

    /// Pick one of `2^sel.len()` buses.
    pub fn select(&mut self, sel: &[Node], choices: &[Bus]) -> Bus {
        assert_eq!(choices.len(), 1 << sel.len());
        if sel.is_empty() {
            return choices[0].clone();
        }
        let (low, high) = choices.split_at(choices.len() / 2);
        let top = sel.len() - 1;
        let a = self.select(&sel[..top], low);
        let b = self.select(&sel[..top], high);
        self.mux_bus(sel[top], &a, &b)
    }

    /// Turn an n-bit number into `2^n` wires of which exactly one is high.
    pub fn decoder(&mut self, sel: &[Node]) -> Vec<Node> {
        self.decoder_n(sel, 1 << sel.len())
    }

    /// Like `decoder`, but only builds the first `count` output lines.
    /// Big decoders are built in two halves (row and column), as in real
    /// memory chips: fewer transistors, and far less switching.
    pub fn decoder_n(&mut self, sel: &[Node], count: usize) -> Vec<Node> {
        if sel.len() > 3 {
            let half = sel.len() / 2;
            let low = self.decoder(&sel[..half]);
            let high = self.decoder_n(&sel[half..], count.div_ceil(low.len()).min(1 << (sel.len() - half)));
            return (0..count)
                .map(|value| self.and(low[value % low.len()], high[value / low.len()]))
                .collect();
        }
        let inverted: Vec<Node> = sel.iter().map(|&s| self.not(s)).collect();
        (0..count)
            .map(|value| {
                let terms: Vec<Node> = (0..sel.len())
                    .map(|bit| {
                        if value >> bit & 1 == 1 {
                            sel[bit]
                        } else {
                            inverted[bit]
                        }
                    })
                    .collect();
                self.and_all(&terms)
            })
            .collect()
    }

    // ----- arithmetic -----

    /// One-bit full adder made of nine NAND gates. Returns (sum, carry).
    pub fn full_adder(&mut self, a: Node, b: Node, cin: Node) -> (Node, Node) {
        let n1 = self.nand(a, b);
        let n2 = self.nand(a, n1);
        let n3 = self.nand(b, n1);
        let half = self.nand(n2, n3);
        let n4 = self.nand(half, cin);
        let n5 = self.nand(half, n4);
        let n6 = self.nand(cin, n4);
        let sum = self.nand(n5, n6);
        let carry = self.nand(n4, n1);
        (sum, carry)
    }

    /// Ripple-carry adder. Returns (sum, carry out).
    pub fn adder(&mut self, a: &[Node], b: &[Node], cin: Node) -> (Bus, Node) {
        assert_eq!(a.len(), b.len());
        let mut carry = cin;
        let mut sum = Vec::with_capacity(a.len());
        for i in 0..a.len() {
            let (s, c) = self.full_adder(a[i], b[i], carry);
            sum.push(s);
            carry = c;
        }
        (sum, carry)
    }

    /// Like `adder`, but also returns the carry out of every bit, so the CPU
    /// can take its carry flag from whichever bit is currently the top one.
    pub fn adder_carries(&mut self, a: &[Node], b: &[Node], cin: Node) -> (Bus, Bus) {
        assert_eq!(a.len(), b.len());
        let mut carry = cin;
        let mut sum = Vec::with_capacity(a.len());
        let mut carries = Vec::with_capacity(a.len());
        for i in 0..a.len() {
            let (s, c) = self.full_adder(a[i], b[i], carry);
            sum.push(s);
            carries.push(c);
            carry = c;
        }
        (sum, carries)
    }

    // ----- memory -----

    /// Level-sensitive latch: follows `d` while `enable` is high, then holds.
    /// Writes its value onto the existing wire `q`.
    fn latch_into(&mut self, d: Node, enable: Node, q: Node) {
        let set = self.nand(d, enable);
        let reset = self.nand(set, enable);
        let qbar = self.node();
        self.nand_into(set, qbar, q);
        self.nand_into(reset, q, qbar);
    }

    /// Master/slave flip-flop driven by a two-phase, non-overlapping clock.
    /// Phase 1 captures `d`; phase 2 shows it on `q`. `q` must already exist so
    /// that logic can read it before `d` has been built (feedback loops).
    pub fn flip_flop(&mut self, d: Node, phi1: Node, phi2: Node, q: Node) {
        let master = self.node();
        self.latch_into(d, phi1, master);
        self.latch_into(master, phi2, q);
    }

    /// One-hot selection: OR over `i` of (`sels[i]` AND `buses[i]`).
    /// Built as NAND gates feeding an AND tree, then inverted.
    pub fn and_or(&mut self, sels: &[Node], buses: &[Bus]) -> Bus {
        assert_eq!(sels.len(), buses.len());
        let width = buses[0].len();
        (0..width)
            .map(|bit| {
                let nands: Vec<Node> = sels
                    .iter()
                    .zip(buses)
                    .map(|(&s, b)| self.nand(s, b[bit]))
                    .collect();
                let all = self.and_all(&nands);
                self.not(all)
            })
            .collect()
    }

    /// A bank of latches. Word `i` copies `data` while `write[i]` is high and
    /// holds its value otherwise. Returns the stored bits of every word.
    pub fn memory(&mut self, write: &[Node], data: &[Node]) -> Vec<Bus> {
        write
            .iter()
            .map(|&w| {
                data.iter()
                    .map(|&d| {
                        let q = self.node();
                        self.latch_into(d, w, q);
                        q
                    })
                    .collect()
            })
            .collect()
    }

    pub fn wires(&mut self, width: usize) -> Bus {
        (0..width).map(|_| self.node()).collect()
    }

    pub fn inputs(&mut self, width: usize) -> Bus {
        (0..width).map(|_| self.input()).collect()
    }
}