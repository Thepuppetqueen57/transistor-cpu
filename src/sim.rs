//! Switch-level transistor simulator.
//!
//! The only things that exist here are wires (nodes) and MOSFETs. There is no
//! concept of a gate, an adder or a register: those are just arrangements of
//! transistors built on top of this file.

use std::collections::VecDeque;

pub type Node = usize;

/// The power rail (logic 1).
pub const VDD: Node = 0;
/// The ground rail (logic 0).
pub const GND: Node = 1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// Conducts when its gate is high.
    Nmos,
    /// Conducts when its gate is low.
    Pmos,
}

/// One MOSFET. `a` and `b` are the two ends of the channel (source/drain).
#[derive(Clone, Copy, Debug)]
pub struct Transistor {
    pub kind: Kind,
    pub gate: Node,
    pub a: Node,
    pub b: Node,
}

pub struct Circuit {
    pub transistors: Vec<Transistor>,
    value: Vec<bool>,
    /// Nodes driven from outside: the power rails and the input pins.
    fixed: Vec<bool>,
    /// For each node, the transistors whose gate is wired to it.
    gated_by: Vec<Vec<usize>>,
    /// For each node, the transistors whose channel touches it.
    channels: Vec<Vec<usize>>,
    queue: VecDeque<Node>,
    queued: Vec<bool>,
    /// Scratch space for walking a group of connected nodes.
    group: Vec<Node>,
    visited: Vec<u64>,
    stamp: u64,
    /// How many times any wire has changed voltage.
    pub switch_events: u64,
}

impl Circuit {
    pub fn new() -> Self {
        let mut c = Circuit {
            transistors: Vec::new(),
            value: Vec::new(),
            fixed: Vec::new(),
            gated_by: Vec::new(),
            channels: Vec::new(),
            queue: VecDeque::new(),
            queued: Vec::new(),
            group: Vec::new(),
            visited: Vec::new(),
            stamp: 0,
            switch_events: 0,
        };
        let vdd = c.node();
        let gnd = c.node();
        debug_assert!(vdd == VDD && gnd == GND);
        c.value[VDD] = true;
        c.fixed[VDD] = true;
        c.fixed[GND] = true;
        c
    }

    /// Create a new, unconnected wire.
    pub fn node(&mut self) -> Node {
        self.value.push(false);
        self.fixed.push(false);
        self.gated_by.push(Vec::new());
        self.channels.push(Vec::new());
        self.queued.push(false);
        self.visited.push(0);
        self.value.len() - 1
    }

    /// Create a wire that is driven from outside the chip.
    pub fn input(&mut self) -> Node {
        let n = self.node();
        self.fixed[n] = true;
        n
    }

    pub fn node_count(&self) -> usize {
        self.value.len()
    }

    pub fn nmos(&mut self, gate: Node, a: Node, b: Node) {
        self.add(Kind::Nmos, gate, a, b);
    }

    pub fn pmos(&mut self, gate: Node, a: Node, b: Node) {
        self.add(Kind::Pmos, gate, a, b);
    }

    fn add(&mut self, kind: Kind, gate: Node, a: Node, b: Node) {
        let id = self.transistors.len();
        self.transistors.push(Transistor { kind, gate, a, b });
        self.gated_by[gate].push(id);
        self.channels[a].push(id);
        self.channels[b].push(id);
    }

    /// The voltage on every wire: the complete state of the chip.
    pub fn snapshot(&self) -> Vec<bool> {
        self.value.clone()
    }

    /// Put every wire back as `snapshot` found it.
    pub fn restore(&mut self, snapshot: Vec<bool>) {
        assert_eq!(snapshot.len(), self.value.len());
        self.value = snapshot;
    }

    pub fn read(&self, n: Node) -> bool {
        self.value[n]
    }

    /// Change the voltage on an input pin and let the circuit react.
    pub fn set(&mut self, n: Node, v: bool) {
        assert!(self.fixed[n] && n != VDD && n != GND, "not an input pin");
        if self.value[n] != v {
            self.value[n] = v;
            self.switched(n);
            for i in 0..self.channels[n].len() {
                let t = self.transistors[self.channels[n][i]];
                self.enqueue(t.a);
                self.enqueue(t.b);
            }
            self.settle();
        }
    }

    /// Evaluate every wire once. Called after the circuit has been built.
    pub fn power_on(&mut self) {
        for n in 0..self.node_count() {
            self.enqueue(n);
        }
        self.settle();
    }

    fn enqueue(&mut self, n: Node) {
        if !self.fixed[n] && !self.queued[n] {
            self.queued[n] = true;
            self.queue.push_back(n);
        }
    }

    fn conducts(&self, t: &Transistor) -> bool {
        self.value[t.gate] == (t.kind == Kind::Nmos)
    }

    /// A wire changed, so every transistor it controls just opened or closed.
    fn switched(&mut self, n: Node) {
        self.switch_events += 1;
        for i in 0..self.gated_by[n].len() {
            let t = self.transistors[self.gated_by[n][i]];
            self.enqueue(t.a);
            self.enqueue(t.b);
        }
    }

    /// Propagate changes until nothing moves any more.
    fn settle(&mut self) {
        let mut budget = 200 * self.node_count() as u64 + 1000;
        while let Some(n) = self.queue.pop_front() {
            self.queued[n] = false;
            self.resolve(n);
            budget -= 1;
            assert!(budget > 0, "circuit is oscillating");
        }
    }

    /// Find every wire joined to `start` through conducting transistors and
    /// work out what voltage that whole group sits at.
    fn resolve(&mut self, start: Node) {
        self.stamp += 1;
        self.group.clear();
        self.group.push(start);
        self.visited[start] = self.stamp;

        let (mut pulled_low, mut pulled_high) = (false, false);
        let mut i = 0;
        while i < self.group.len() {
            let n = self.group[i];
            i += 1;
            for &id in &self.channels[n] {
                let t = self.transistors[id];
                if !self.conducts(&t) {
                    continue;
                }
                let other = if t.a == n { t.b } else { t.a };
                if self.fixed[other] {
                    if self.value[other] {
                        pulled_high = true;
                    } else {
                        pulled_low = true;
                    }
                } else if self.visited[other] != self.stamp {
                    self.visited[other] = self.stamp;
                    self.group.push(other);
                }
            }
        }

        assert!(!(pulled_low && pulled_high), "short circuit at node {start}");
        if !pulled_low && !pulled_high {
            return; // floating: the wires keep the charge they already have
        }

        for i in 0..self.group.len() {
            let n = self.group[i];
            if self.value[n] != pulled_high {
                self.value[n] = pulled_high;
                self.switched(n);
            }
        }
    }
}