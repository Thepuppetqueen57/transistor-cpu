//! The terminal: the only place that touches stdin and stdout. A background
//! thread reads stdin, so a program can ask for a key without waiting.

use crate::cpu::Io;
use std::collections::VecDeque;
use std::io::{IsTerminal, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

const CTRL_C: u8 = 3;

pub struct Console {
    input: Receiver<u8>,
    raw: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Terminal settings to restore when raw mode ends.
    saved: Option<String>,
    at_line_start: bool,
    /// The terminal is raw, but the running program expects whole lines, so
    /// echo and editing are done here (which keeps Ctrl-C working).
    lines: bool,
    ready: VecDeque<u8>,
}

fn stty(args: &[&str]) -> Option<String> {
    let output = Command::new("stty").args(args).stdin(Stdio::inherit()).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

impl Console {
    pub fn new() -> Self {
        let (send, input) = channel();
        let raw = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_raw, thread_stop) = (raw.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin().lock();
            let mut byte = [0u8];
            while matches!(stdin.read(&mut byte), Ok(1)) {
                if byte[0] == CTRL_C && thread_raw.load(Ordering::SeqCst) {
                    thread_stop.store(true, Ordering::SeqCst);
                }
                if send.send(byte[0]).is_err() {
                    break;
                }
            }
        });
        Console { input, raw, stop, saved: None, at_line_start: true, lines: false, ready: VecDeque::new() }
    }

    /// One line typed at the prompt, or `None` at end of input.
    pub fn read_line(&mut self) -> Option<String> {
        let mut bytes = Vec::new();
        loop {
            match self.input.recv() {
                Ok(b'\n') => break,
                Ok(b) => bytes.push(b),
                Err(_) if bytes.is_empty() => return None,
                Err(_) => break,
            }
        }
        Some(String::from_utf8_lossy(&bytes).trim_end_matches('\r').to_string())
    }

    /// Get ready to run a program.
    pub fn begin(&mut self, raw: bool) {
        self.stop.store(false, Ordering::SeqCst);
        self.at_line_start = true;
        self.lines = false;
        self.ready.clear();
        if raw {
            self.enter_raw();
        }
    }

    fn enter_raw(&mut self) {
        if std::io::stdin().is_terminal() {
            self.saved = stty(&["-g"]);
            if self.saved.is_some() && stty(&["-icanon", "-echo", "-isig", "min", "1"]).is_some() {
                self.raw.store(true, Ordering::SeqCst);
            }
        }
    }

    /// The next key typed. In raw mode Ctrl-C is never handed to the program:
    /// it has either just stopped it, or is left over from stopping an earlier
    /// one and is skipped.
    fn next_key(&mut self, wait: bool) -> Option<u8> {
        loop {
            let key = if wait { self.input.recv().ok() } else { self.input.try_recv().ok() }?;
            if key != CTRL_C || !self.raw.load(Ordering::SeqCst) {
                return Some(key);
            }
            if self.stop.load(Ordering::SeqCst) {
                return None;
            }
        }
    }

    /// Collect a typed line, echoing it, as the terminal itself would.
    fn line_key(&mut self, wait: bool) -> Option<u8> {
        let mut line = Vec::new();
        while self.ready.is_empty() {
            match self.next_key(wait || !line.is_empty()) {
                None => return None,
                Some(4) if line.is_empty() => return None, // Ctrl-D
                Some(8 | 127) => {
                    if line.pop().is_some() {
                        self.write(b"\x08 \x08");
                    }
                }
                Some(b) => {
                    self.write(&[b]);
                    line.push(b);
                    if b == b'\n' {
                        self.ready.extend(line.drain(..));
                    }
                }
            }
            std::io::stdout().flush().ok();
        }
        self.ready.pop_front()
    }

    /// Put the terminal back the way it was.
    pub fn end(&mut self) {
        if let Some(saved) = self.saved.take() {
            stty(&[&saved]);
        }
        self.raw.store(false, Ordering::SeqCst);
        if !self.at_line_start {
            println!();
        }
        std::io::stdout().flush().ok();
    }

    fn write(&mut self, bytes: &[u8]) {
        std::io::stdout().write_all(bytes).ok();
        self.at_line_start = bytes.ends_with(b"\n");
    }
}

impl Io for Console {
    fn getc(&mut self, wait: bool) -> Option<u8> {
        std::io::stdout().flush().ok();
        if self.lines {
            return self.line_key(wait);
        }
        self.next_key(wait)
    }

    fn putc(&mut self, byte: u8) {
        self.write(&[byte]);
    }

    fn putn(&mut self, value: u128) {
        self.write(format!("{value}\n").as_bytes());
    }

    fn sleep(&mut self, milliseconds: u16) {
        std::io::stdout().flush().ok();
        std::thread::sleep(Duration::from_millis(milliseconds as u64));
    }

    fn set_raw(&mut self, raw: bool) {
        if raw && self.saved.is_none() {
            self.enter_raw();
        }
        self.lines = !raw && self.raw.load(Ordering::SeqCst);
    }

    fn fresh_line(&mut self) {
        if !self.at_line_start {
            self.write(b"\n");
        }
    }

    fn clear_interrupt(&mut self) {
        self.stop.store(false, Ordering::SeqCst);
    }

    fn interrupted(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}