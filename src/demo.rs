//! Dane przykładowe do zrzutów ekranu w README (`--features demo`). W wydawanym programie tego modułu nie ma.
use crate::estimate::Size;
use crate::model::*;
use crate::restore::Target;
use crate::winutil::*;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Okno pokazuje nowy komputer bez drukarek (zakładka przywracania) zamiast starego.
static NEW_PC: AtomicBool = AtomicBool::new(false);

const PRINTERS: [(&str, &str, &str, &str); 12] = [
    ("Brother-HL-L2350-Home", "Brother HL-L2350DW series", "192.0.2.21", "192.0.2.21"),
    ("Canon-Office", "Canon Generic Plus UFR II", "192.0.2.22", "192.0.2.22"),
    ("Epson-L6270-Photos", "EPSON L6270 Series", "192.0.2.23", "192.0.2.23"),
    ("HP-M404-Office", "HP Universal Printing PCL 6", "192.0.2.31", "192.0.2.31"),
    ("HP-M404-Reception", "HP Universal Printing PCL 6", "WSD-5f0c2a61-7b1e-4f0a-9d3c-1c2b3a4d5e6f.0032", ""),
    ("HP-P3015-Accounting", "HP Universal Printing PCL 6", "192.0.2.32", "192.0.2.32"),
    ("Konica-C364-Corridor", "KONICA MINOLTA C364SeriesPCL", "192.0.2.40", "192.0.2.40"),
    ("Kyocera-Warehouse", "Kyocera ECOSYS P3145dn KX", "192.0.2.41", "192.0.2.41"),
    ("Microsoft Print to PDF", "Microsoft Print To PDF", "PORTPROMPT:", ""),
    ("Zebra-GK420d-Packing", "ZDesigner GK420d", "192.0.2.51", "192.0.2.51"),
    ("Zebra-ZQ620-Mobile", "ZDesigner ZQ620 Plus (ZPL)", "LAN_ZQ620", "192.0.2.52"),
    ("Zebra-ZT410-Labels", "ZDesigner ZT410-203dpi ZPL", "192.0.2.53", "192.0.2.53"),
];

pub fn system_info() -> SystemInfo {
    let new = NEW_PC.load(Ordering::Relaxed);
    SystemInfo {
        computer: if new { "NEW-PC" } else { "OLD-PC" }.into(),
        os_name: if new { "Windows 11 Pro" } else { "Windows 10 Pro" }.into(),
        major: 10,
        build: if new { 26100 } else { 19045 },
        product_type: 1,
        environment: "Windows x64".into(),
        ..Default::default()
    }
}

fn printers() -> Vec<Printer> {
    let one = |&(name, driver, port, _): &(&str, &str, &str, &str)| {
        let shared = name.starts_with("HP-M404");
        Printer {
            name: name.into(),
            kind: if driver.starts_with("Microsoft") { Kind::System } else { Kind::Normal },
            driver: driver.into(),
            port: port.into(),
            share_name: if shared { name.into() } else { String::new() },
            attributes: if shared { crate::spooler::ATTR_SHARED } else { 0 },
            ..Default::default()
        }
    };
    PRINTERS.iter().map(one).collect()
}

fn ports() -> Vec<Port> {
    let one = |&(_, _, port, host): &(&str, &str, &str, &str)| {
        let native = port == host;
        Port {
            name: port.into(),
            monitor: if native { "TCPMON.DLL" } else if port.starts_with("LAN") { "ZDesigner Port Monitor" } else { "WSD Port Monitor" }.into(),
            tcp: native.then(|| TcpPort { host: host.into(), protocol: 1, port_number: 9100, ..Default::default() }),
            suggested_host: if native { String::new() } else { host.into() },
            ..Default::default()
        }
    };
    PRINTERS.iter().map(one).collect()
}

pub fn scan() -> (Vec<Printer>, Vec<Port>) {
    if NEW_PC.load(Ordering::Relaxed) { Default::default() } else { (printers(), ports()) }
}

pub fn target() -> Target {
    Target { system: system_info(), printers: vec![], ports: vec![Port { name: "PORTPROMPT:".into(), monitor: "Local Port".into(), ..Default::default() }], drivers: vec![] }
}

pub fn size_of_package(driver: &str) -> Size {
    let mb = if driver.starts_with("HP") { 24 } else { 31 };
    Size { packed: mb << 20, raw: (mb * 4) << 20 }
}

/// Zapisuje przykładową kopię i przełącza okno na nowy komputer.
pub fn open_on_new_pc(file: &Path) -> Result<()> {
    let mut names: Vec<&str> = PRINTERS.iter().map(|p| p.1).collect();
    names.dedup();
    let m = Manifest {
        format: "PrintersBackup".into(),
        format_version: 1,
        created: "2026-12-26 18:30:00".into(),
        source: system_info(),
        printers: printers(),
        ports: ports(),
        drivers: names.iter().map(|n| Driver { name: n.to_string(), environment: "Windows x64".into(), driver_version: 1, package: Some(n.to_string()), ..Default::default() }).collect(),
        packages: names.iter().map(|n| Package { id: n.to_string(), targets: vec!["NTamd64".into()], ..Default::default() }).collect(),
        ..Default::default()
    };
    let bad = |e: &dyn std::fmt::Display| Error::msg(e.to_string());
    let mut z = zip::ZipWriter::new(std::fs::File::create(file).map_err(|e| bad(&e))?);
    z.start_file("manifest.json", zip::write::SimpleFileOptions::default()).map_err(|e| bad(&e))?;
    z.write_all(&serde_json::to_vec(&m).map_err(|e| bad(&e))?).map_err(|e| bad(&e))?;
    z.finish().map_err(|e| bad(&e))?;
    NEW_PC.store(true, Ordering::Relaxed);
    Ok(())
}
