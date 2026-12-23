//! The other chips on the board. The CPU is made of transistors; RAM and the
//! disk are too big for that (gigabytes), so they are modelled by what they do.
//! The CPU reaches them only through its address and data pins.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const MIN_RAM: u64 = 8 << 10;
pub const MIN_DISK: u64 = 4 << 10;
pub const MAX_DISK: u64 = 4 << 30;

const PAGE: usize = 4096;

/// Word-addressed memory. Pages are only allocated once something is stored,
/// so a large RAM costs the host nothing until a program fills it.
pub struct Ram {
    bytes: u64,
    word_bytes: usize,
    pages: HashMap<u64, Box<[u8; PAGE]>>,
}

impl Ram {
    pub fn new(bytes: u64, word_bytes: usize) -> Self {
        Ram { bytes, word_bytes, pages: HashMap::new() }
    }

    /// Installed size in bytes.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn words(&self) -> u64 {
        self.bytes / self.word_bytes as u64
    }

    pub fn clear(&mut self) {
        self.pages.clear();
    }

    /// Addresses past the end read as 0.
    pub fn read(&self, address: u64) -> u128 {
        if address >= self.words() {
            return 0;
        }
        let start = address * self.word_bytes as u64;
        let mut value = 0u128;
        for i in 0..self.word_bytes {
            let at = start + i as u64;
            if let Some(page) = self.pages.get(&(at / PAGE as u64)) {
                value |= (page[at as usize % PAGE] as u128) << (8 * i);
            }
        }
        value
    }

    /// Writes past the end are ignored.
    pub fn write(&mut self, address: u64, value: u128) {
        if address >= self.words() {
            return;
        }
        let start = address * self.word_bytes as u64;
        for i in 0..self.word_bytes {
            let at = start + i as u64;
            let page = self.pages.entry(at / PAGE as u64).or_insert_with(|| Box::new([0; PAGE]));
            page[at as usize % PAGE] = (value >> (8 * i)) as u8;
        }
    }
}

trait Storage: Read + Write + Seek {}
impl<T: Read + Write + Seek> Storage for T {}

/// A byte-addressed disk. Every write goes straight to its backing file.
pub struct Disk {
    storage: Box<dyn Storage>,
    size: u64,
}

fn check_size(size: u64) -> io::Result<()> {
    if (MIN_DISK..=MAX_DISK).contains(&size) {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidData, "a disk must be 4 KB to 4 GB"))
    }
}

impl Disk {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        let size = file.metadata()?.len();
        check_size(size)?;
        Ok(Disk { storage: Box::new(file), size })
    }

    /// Make a new, blank disk file. Never overwrites an existing one.
    pub fn create(path: &Path, size: u64) -> io::Result<Self> {
        check_size(size)?;
        let file: File = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
        file.set_len(size)?;
        Ok(Disk { storage: Box::new(file), size })
    }

    /// A disk that only lives in memory (used by the tests).
    #[allow(dead_code)]
    pub fn in_memory(size: u64) -> Self {
        Disk { storage: Box::new(Cursor::new(vec![0; size as usize])), size }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// Fill `buffer` from `address`. Anything past the end reads as 0.
    pub fn read(&mut self, address: u64, buffer: &mut [u8]) {
        buffer.fill(0);
        let n = self.size.saturating_sub(address).min(buffer.len() as u64) as usize;
        if n > 0 {
            let done = self
                .storage
                .seek(SeekFrom::Start(address))
                .and_then(|_| self.storage.read_exact(&mut buffer[..n]));
            if let Err(e) = done {
                eprintln!("disk read error: {e}");
            }
        }
    }

    /// Writes past the end are ignored.
    pub fn write(&mut self, address: u64, data: &[u8]) {
        let n = self.size.saturating_sub(address).min(data.len() as u64) as usize;
        if n > 0 {
            let done = self
                .storage
                .seek(SeekFrom::Start(address))
                .and_then(|_| self.storage.write_all(&data[..n]));
            if let Err(e) = done {
                eprintln!("disk write error: {e}");
            }
        }
    }
}

/// Read `4096`, `8K`, `16 MB`, `2g` and so on as a number of bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_uppercase();
    let text = text.strip_suffix('B').unwrap_or(&text);
    let (number, shift) = match text.chars().last()? {
        'K' => (&text[..text.len() - 1], 10),
        'M' => (&text[..text.len() - 1], 20),
        'G' => (&text[..text.len() - 1], 30),
        _ => (text, 0),
    };
    number.trim().parse::<u64>().ok()?.checked_mul(1 << shift)
}

pub fn size_text(bytes: u64) -> String {
    for (shift, unit) in [(30, "GB"), (20, "MB"), (10, "KB")] {
        if bytes >= 1 << shift && bytes % (1 << shift) == 0 {
            return format!("{} {unit}", bytes >> shift);
        }
    }
    format!("{bytes} bytes")
}

/// How much RAM the host machine has, if we can find out.
pub fn host_ram() -> Option<u64> {
    let output = |program: &str, args: &[&str]| {
        let out = std::process::Command::new(program).args(args).output().ok()?;
        String::from_utf8(out.stdout).ok()?.trim().parse::<u64>().ok()
    };
    if cfg!(target_os = "linux") {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = info.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
        line.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|k| k * 1024)
    } else if cfg!(target_os = "windows") {
        output("powershell", &["-NoProfile", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"])
    } else {
        output("sysctl", &["-n", "hw.memsize"]).or_else(|| output("sysctl", &["-n", "hw.physmem"]))
    }
}

/// The largest RAM that may be installed: three quarters of the host's.
/// Asked once: `ASM` checks it for every program it runs.
pub fn max_ram() -> u64 {
    static LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        // if the host will not say, assume a modest 4 GB machine
        (host_ram().unwrap_or(4 << 30) / 4 * 3).max(MIN_RAM)
    })
}