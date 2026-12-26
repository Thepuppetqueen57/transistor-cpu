//! T: a small high-level language that is turned into TransistorCPU assembly.
//!
//! It reads like C, Java or Rust: functions, `if`/`else`, `while`, `for`,
//! `break`, `continue`, `return`, semicolons and curly brackets. A T program
//! is written as assembly text, which the assembler then turns into machine
//! code. Everything is an unsigned number as wide as the program's `.bits`.
//!
//! ```text
//! .bits 8                  // optional, 8 if left out
//! .ram 16K                 // optional: the least RAM the program needs
//! import "util.t";         // another .t file on the disk
//!
//! const LIMIT = 10;
//! let total = 0;           // a global variable
//! let buf[16];             // a global array of 16 values
//!
//! fn square(x) { return x * x; }
//!
//! fn main() {
//!     for (let i = 0; i < LIMIT; i += 1) {
//!         total += square(i);
//!     }
//!     putn(total);         // a number, then a new line
//!     puts("done\n");      // text
//! }
//! ```
//!
//! Local variables are declared with `let` and may be assigned any time.
//! Operators are C's: `+ - * / %`, `& | ^ ~ << >>`, `== != < <= > >=`,
//! `&& || !`, and `+= -= ...`. Division and multiplication are done in
//! software, so they are slower than addition.
//!
//! Built-in functions: `putc(c)` writes one character, `putn(n)` writes a
//! number and a new line, `puts("text")` writes text, `getc()` and `pollc()`
//! read a key (0 if there is none), `input(n)` reads number input `n`,
//! `sleep(ms)`, `exit()` stops the program, `peek(a)` and `poke(a, v)` read
//! and write one word of RAM.
//!
//! Only global variables can be arrays. Arrays and single values are
//! addressed by name; `buf` on its own gives the address of the array.

mod codegen;
mod lexer;
mod parser;
#[cfg(test)]
mod tests;

use crate::devices::parse_size;
use parser::{File, ItemKind};
use std::collections::HashSet;

/// The width of a program that does not say.
pub const DEFAULT_BITS: usize = 8;

/// Turn the T program `source`, named `name`, into assembly text. `find`
/// gives the text of an imported file, or `None` if there is no such file.
pub fn transpile(
    name: &str,
    source: &str,
    find: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
) -> Result<String, String> {
    let main = parser::parse(name, source)?;
    // imports first, each file once, so that a file is always seen before its user
    let mut seen = HashSet::from([name.to_uppercase()]);
    let mut files = Vec::new();
    gather(&main, find, &mut seen, &mut files)?;

    let mut bits = DEFAULT_BITS;
    let mut ram: Option<u64> = None;
    for directive in &main.directives {
        match directive.name.as_str() {
            "bits" => bits = bits_directive(&main.name, directive.line, &directive.arg)?,
            "ram" => ram = Some(ram_directive(&main.name, directive.line, &directive.arg)?),
            _ => return Err(unknown_directive(&main.name, directive)),
        }
    }
    for file in &files {
        for directive in &file.directives {
            match directive.name.as_str() {
                "bits" => {
                    if bits_directive(&file.name, directive.line, &directive.arg)? != bits {
                        return Err(format!(
                            "{}:{}: this file says .bits {}, but the program is {bits} bits",
                            file.name, directive.line, directive.arg
                        ));
                    }
                }
                "ram" => {
                    let size = ram_directive(&file.name, directive.line, &directive.arg)?;
                    ram = Some(ram.map_or(size, |r| r.max(size)));
                }
                _ => return Err(unknown_directive(&file.name, directive)),
            }
        }
    }

    files.push(main);
    codegen::generate(bits, &files, ram, name)
}

/// Read every file that `file` imports, and the files they import, into `out`.
fn gather(
    file: &File,
    find: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
    seen: &mut HashSet<String>,
    out: &mut Vec<File>,
) -> Result<(), String> {
    for item in &file.items {
        if let ItemKind::Import(path) = &item.kind {
            if !seen.insert(path.to_uppercase()) {
                continue;
            }
            let text = find(path)?
                .ok_or_else(|| format!("{}:{}: there is no file called {path}", file.name, item.line))?;
            let imported = parser::parse(path, &text)?;
            gather(&imported, find, seen, out)?;
            out.push(imported);
        }
    }
    Ok(())
}

fn bits_directive(file: &str, line: usize, arg: &str) -> Result<usize, String> {
    arg.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=128).contains(n))
        .ok_or_else(|| format!("{file}:{line}: .bits needs a number from 1 to 128, like .bits 8"))
}

fn ram_directive(file: &str, line: usize, arg: &str) -> Result<u64, String> {
    parse_size(arg).ok_or_else(|| format!("{file}:{line}: .ram needs a size, like .ram 16K"))
}

fn unknown_directive(file: &str, directive: &parser::Directive) -> String {
    format!("{file}:{}: unknown directive .{} (use .bits or .ram)", directive.line, directive.name)
}
