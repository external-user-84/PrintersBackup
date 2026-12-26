//! PrintersBackup: kopia zapasowa i przywracanie drukarek Windows.
#![cfg(windows)]

pub mod archive;
pub mod backup;
pub mod compat;
#[cfg(feature = "demo")]
pub mod demo;
pub mod diag;
pub mod estimate;
pub mod gui;
pub mod i18n;
pub mod model;
pub mod ports;
pub mod restore;
pub mod security;
pub mod spooler;
pub mod winutil;
