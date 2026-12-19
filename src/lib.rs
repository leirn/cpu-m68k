//! Motorola 68000 CPU core.
//!
//! The core knows nothing about the memory map: the host machine implements
//! [`Bus`] and drives the CPU with [`Cpu::step`].
//!
//! The two-word prefetch queue is modelled explicitly ([`Cpu::prefetch`]),
//! since it is visible to software and to the per-instruction test suites.
#![no_std]
#![forbid(unsafe_code)]

mod bus;
mod cpu;
mod decode;
pub mod instruction;

pub use bus::Bus;
pub use cpu::{Cpu, Registers, sr};
pub use cpu_bus;
pub use decode::decode;
pub use instruction::Instruction;
