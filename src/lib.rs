//! Open Omen Hub: fan, thermal and lighting control for HP OMEN and Victus laptops.
//!
//! Hardware knowledge comes from OmenMon by Piotr Szczepański (GPL-3.0) and
//! from the Linux kernel's `hp-wmi` driver.

// Drawing and FFI code reads better with these than without.
#![allow(
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::missing_transmute_annotations,
    clippy::manual_dangling_ptr
)]

pub mod bios;
pub mod config;
pub mod curve;
pub mod ec;
pub mod engine;
pub mod fps;
pub mod hal;
pub mod import;
pub mod log;
pub mod os;
pub mod ui;
