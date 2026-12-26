//! Dane przykładowe do zrzutów ekranu w README (`--features demo`). W wydawanym programie tego modułu nie ma.
use crate::estimate::Size;
use crate::model::*;
use crate::restore::Target;
use crate::winutil::*;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Okno pokazuje nowy, pusty serwer (zakładka przywracania) zamiast starego.
static NEW_SERVER: AtomicBool = AtomicBool::new(false);

const PRINTERS: [(&str, &str, &str, &str); 14] = [
    ("GK420d-Packing-1", "ZDesigner GK420d", "10.0.20.31", "10.0.20.31"),
    ("GK420d-Packing-2", "ZDesigner GK420d", "10.0.20.32", "10.0.20.32"),
    ("GK420d-Packing-3", "ZDesigner GK420d", "10.0.20.33", "10.0.20.33"),
    ("HP-M404-Office", "HP Universal Printing PCL 6", "10.0.10.15", "10.0.10.15"),
    ("HP-M404-Reception", "HP Universal Printing PCL 6", "WSD-5f0c2a61-7b1e-4f0a-9d3c-1c2b3a4d5e6f.0032", ""),
    ("HP-P3015-Accounting", "HP Universal Printing PCL 6", "10.0.10.16", "10.0.10.16"),
    ("Microsoft Print to PDF", "Microsoft Print To PDF", "PORTPROMPT:", ""),
    ("ZQ620-Mobile-1", "ZDesigner ZQ620 Plus (ZPL)", "LAN_ZQ620_1", "10.0.20.51"),
    ("ZQ620-Mobile-2", "ZDesigner ZQ620 Plus (ZPL)", "10.0.20.52", "10.0.20.52"),
    ("ZQ620-Mobile-3", "ZDesigner ZQ620 Plus (ZPL)", "10.0.20.53", "10.0.20.53"),
    ("ZQ620-Mobile-4", "ZDesigner ZQ620 Plus (ZPL)", "10.0.20.54", "10.0.20.54"),
    ("ZT230-Returns", "Zebra ZT230 (203 dpi)", "10.0.20.12", "10.0.20.12"),
    ("ZT410-Dock-1", "ZDesigner ZT410-203dpi ZPL", "10.0.20.21", "10.0.20.21"),
    ("ZT410-Dock-2", "ZDesigner ZT410-203dpi ZPL", "10.0.20.22", "10.0.20.22"),
];

pub fn system_info() -> SystemInfo {
    let new = NEW_SERVER.load(Ordering::Relaxed);
    SystemInfo {
        computer: if new { "PRINT-02" } else { "PRINT-01" }.into(),
        os_name: if new { "Windows Server 2025 Standard" } else { "Windows Server 2016 Standard" }.into(),
        major: 10,
        build: if new { 26100 } else { 14393 },
        product_type: 3,
        environment: "Windows x64".into(),
        ..Default::default()
    }
}

fn printers() -> Vec<Printer> {
    let one = |&(name, driver, port, _): &(&str, &str, &str, &str)| {
        let shared = name.starts_with("ZT410") || name.starts_with("HP-");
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
    if NEW_SERVER.load(Ordering::Relaxed) { Default::default() } else { (printers(), ports()) }
}

pub fn target() -> Target {
    Target { system: system_info(), printers: vec![], ports: vec![Port { name: "PORTPROMPT:".into(), monitor: "Local Port".into(), ..Default::default() }], drivers: vec![] }
}

pub fn size_of_package(driver: &str) -> Size {
    let mb = if driver.starts_with("HP") { 24 } else { 31 };
    Size { packed: mb << 20, raw: (mb * 4) << 20 }
}

/// Zapisuje przykładową kopię i przełącza okno na nowy serwer.
pub fn open_on_new_server(file: &Path) -> Result<()> {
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
    NEW_SERVER.store(true, Ordering::Relaxed);
    Ok(())
}
