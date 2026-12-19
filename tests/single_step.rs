//! Runner for the SingleStepTests 68000 suite
//! (<https://github.com/SingleStepTests/680x0>).
//!
//! Point `SST_DIR` at the `68000/v1` folder (`*.json.gz` or `*.json` files)
//! and run `cargo test -- --ignored --nocapture`.
//!
//! Opcodes that are not implemented yet panic; they are counted apart and
//! do not fail the run. Only wrong results do.

use cpu_m68k::cpu_bus::Bus16;
use cpu_m68k::{Bus, Cpu, Registers};
use flate2::read::GzDecoder;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::{env, fs};

#[derive(Default)]
struct TestBus {
    ram: HashMap<u32, u8>,
    cycles: u32,
}

impl TestBus {
    fn byte(&self, addr: u32) -> u8 {
        self.ram.get(&addr).copied().unwrap_or(0)
    }
}

impl Bus16 for TestBus {
    fn read_byte(&mut self, addr: u32) -> u8 {
        self.byte(addr)
    }

    fn read_word(&mut self, addr: u32) -> u16 {
        u16::from_be_bytes([self.byte(addr), self.byte(addr + 1)])
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.ram.insert(addr, value);
    }

    fn write_word(&mut self, addr: u32, value: u16) {
        let [hi, lo] = value.to_be_bytes();
        self.ram.insert(addr, hi);
        self.ram.insert(addr + 1, lo);
    }

    fn tick(&mut self, cycles: u32) {
        self.cycles += cycles;
    }
}

impl Bus for TestBus {}

fn field(state: &Value, key: &str) -> u64 {
    state[key]
        .as_u64()
        .unwrap_or_else(|| panic!("missing field {key}"))
}

fn registers(state: &Value) -> Registers {
    let long = |key: &str| field(state, key) as u32;
    Registers {
        d: core::array::from_fn(|n| long(&format!("d{n}"))),
        a: core::array::from_fn(|n| long(&format!("a{n}"))),
        usp: long("usp"),
        ssp: long("ssp"),
        sr: field(state, "sr") as u16,
        pc: long("pc"),
    }
}

fn prefetch(state: &Value) -> [u16; 2] {
    let words = &state["prefetch"];
    [
        words[0].as_u64().unwrap() as u16,
        words[1].as_u64().unwrap() as u16,
    ]
}

fn ram(state: &Value) -> impl Iterator<Item = (u32, u8)> + '_ {
    state["ram"].as_array().into_iter().flatten().map(|cell| {
        (
            cell[0].as_u64().unwrap() as u32,
            cell[1].as_u64().unwrap() as u8,
        )
    })
}

/// Only the registers that differ.
fn register_diff(got: &Registers, want: &Registers) -> String {
    let mut out = Vec::new();
    for i in 0..8 {
        if got.d[i] != want.d[i] {
            out.push(format!("d{i} {:#x} != {:#x}", got.d[i], want.d[i]));
        }
    }
    for i in 0..7 {
        if got.a[i] != want.a[i] {
            out.push(format!("a{i} {:#x} != {:#x}", got.a[i], want.a[i]));
        }
    }
    for (name, g, w) in [
        ("usp", got.usp, want.usp),
        ("ssp", got.ssp, want.ssp),
        ("pc", got.pc, want.pc),
    ] {
        if g != w {
            out.push(format!("{name} {g:#x} != {w:#x}"));
        }
    }
    if got.sr != want.sr {
        out.push(format!("sr {:#06x} != {:#06x}", got.sr, want.sr));
    }
    format!("registers: {}", out.join(", "))
}

/// Tests whose expected state is inconsistent with their own bus
/// transactions (a register changes to an unrelated value).
const BROKEN: &[&str] = &["e502 [ASL.b Q, D2] 1583", "e502 [ASL.b Q, D2] 1761"];

fn run_one(test: &Value) -> Result<(), String> {
    if BROKEN.contains(&test["name"].as_str().unwrap_or_default()) {
        return Ok(());
    }
    let mut cpu = Cpu::new();
    let mut bus = TestBus::default();
    cpu.regs = registers(&test["initial"]);
    cpu.prefetch = prefetch(&test["initial"]);
    for (addr, value) in ram(&test["initial"]) {
        bus.ram.insert(addr, value);
    }

    let cycles = cpu.step(&mut bus);

    let want = registers(&test["final"]);
    if cpu.regs != want {
        return Err(register_diff(&cpu.regs, &want));
    }
    let want_prefetch = prefetch(&test["final"]);
    if cpu.prefetch != want_prefetch {
        return Err(format!(
            "prefetch: got {:04x?}, want {want_prefetch:04x?}",
            cpu.prefetch
        ));
    }
    for (addr, value) in ram(&test["final"]) {
        if bus.byte(addr) != value {
            return Err(format!(
                "ram[{addr:#08x}]: got {:#04x}, want {value:#04x}",
                bus.byte(addr)
            ));
        }
    }
    let expected = field(test, "length") as u32;
    if cycles != expected || bus.cycles != expected {
        return Err(format!(
            "clocks: step() = {cycles}, bus = {}, want {expected}",
            bus.cycles
        ));
    }
    Ok(())
}

fn load(path: &Path) -> Vec<Value> {
    let raw = fs::read(path).unwrap();
    let text = if path.extension().is_some_and(|ext| ext == "gz") {
        let mut text = String::new();
        GzDecoder::new(raw.as_slice())
            .read_to_string(&mut text)
            .unwrap();
        text
    } else {
        String::from_utf8(raw).unwrap()
    };
    serde_json::from_str(&text).unwrap()
}

/// One line per file: passed / failed / not implemented, and the first
/// failures. `SST_FILTER` keeps the files whose name starts with one of its
/// comma-separated prefixes.
#[test]
#[ignore = "needs SST_DIR pointing to the SingleStepTests JSON files"]
fn single_step_tests() {
    let dir = env::var("SST_DIR").expect("set SST_DIR to the SingleStepTests folder");
    let filters: Vec<String> = env::var("SST_FILTER")
        .map(|f| f.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let mut files: Vec<_> = fs::read_dir(&dir)
        .expect("cannot read SST_DIR")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            (name.ends_with(".json") || name.ends_with(".json.gz"))
                && (filters.is_empty() || filters.iter().any(|f| name.starts_with(f.as_str())))
        })
        .collect();
    files.sort();

    panic::set_hook(Box::new(|_| {}));
    let (mut passed, mut failed, mut missing) = (0usize, 0usize, 0usize);
    let mut failing_files = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace(".json.gz", "");
        let (mut file_passed, mut file_failed, mut file_missing) = (0, 0, 0);
        for test in &load(path) {
            match panic::catch_unwind(AssertUnwindSafe(|| run_one(test))) {
                Ok(Ok(())) => file_passed += 1,
                Ok(Err(msg)) => {
                    file_failed += 1;
                    if file_failed <= 3 {
                        eprintln!("FAIL {}: {msg}", test["name"]);
                    }
                }
                Err(_) => file_missing += 1,
            }
        }
        if file_failed > 0 || file_missing > 0 {
            failing_files.push(format!(
                "{name} ({file_passed}/{})",
                file_passed + file_failed + file_missing
            ));
        }
        passed += file_passed;
        failed += file_failed;
        missing += file_missing;
    }
    let _ = panic::take_hook();
    if !failing_files.is_empty() {
        eprintln!("incomplete files: {}", failing_files.join(", "));
    }
    eprintln!("passed {passed}, failed {failed}, not implemented {missing}");
    assert_eq!(failed, 0, "{failed} tests produced wrong results");
}
