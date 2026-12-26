//! Tworzenie kopii zapasowej.
use crate::archive::Writer;
use crate::model::*;
use crate::spooler::{self, PrinterHandle, RawPrinter};
use crate::winutil::*;
use crate::{ports, tr, trf};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

/// Odbiorca postępu i komunikatów (okno programu albo test).
pub trait Sink {
    fn log(&self, level: Level, text: String);
    fn progress(&self, done: usize, total: usize);
}

fn has_prefix(s: &str, p: &str) -> bool {
    s.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p))
}

pub fn classify(p: &Printer, monitor: &str) -> Kind {
    if p.attributes & spooler::ATTR_NETWORK != 0 && p.name.starts_with("\\\\") {
        return Kind::Connection;
    }
    let store_app = ["Virtual Monitor", "Appmon"].iter().any(|m| monitor.eq_ignore_ascii_case(m));
    if p.attributes & (spooler::ATTR_TS | spooler::ATTR_PER_USER | spooler::ATTR_CLOUD) != 0 || store_app || has_prefix(&p.driver, "Remote Desktop Easy Print") {
        return Kind::Unsupported;
    }
    const SYSTEM: [&str; 11] = [
        "PDFCreator",
        "Adobe PDF Converter",
        "Foxit",
        "CutePDF",
        "Bullzip",
        "RustDesk",
        "Microsoft Print To PDF", "Microsoft XPS Document Writer", "Send to Microsoft OneNote", "Send To OneNote", "Microsoft Shared Fax Driver"];
    if SYSTEM.iter().any(|s| has_prefix(&p.driver, s)) { Kind::System } else { Kind::Normal }
}

/// Lista drukarek do pokazania w oknie, razem z ich portami.
pub fn scan() -> Result<(Vec<Printer>, Vec<Port>)> {
    #[cfg(feature = "demo")]
    if true {
        return Ok(crate::demo::scan());
    }
    let ports = ports::all()?;
    let mut v: Vec<Printer> = spooler::printers()?
        .into_iter()
        .map(|r| {
            let monitor = ports.iter().find(|p| p.name == r.printer.port).map_or("", |p| p.monitor.as_str());
            Printer { kind: classify(&r.printer, monitor), ..r.printer }
        })
        .collect();
    v.sort_by_key(|p| p.name.to_lowercase());
    Ok((v, ports))
}

fn read_details(p: &mut Printer, fallback: Option<Vec<u8>>, sink: &dyn Sink) -> Result<()> {
    const READ_CONTROL: u32 = 0x2_0000;
    const USE: u32 = 0x8;
    let name = p.name.clone();
    let h = match PrinterHandle::open(Some(&name), USE | READ_CONTROL) {
        Ok(h) => h,
        Err(_) => PrinterHandle::open(Some(&name), USE)?,
    };
    let global = h.devmode(8).or(fallback);
    p.user_devmode = h.devmode(9).filter(|u| !spooler::same_settings(Some(u), global.as_deref())).map(Blob);
    p.devmode = global.map(Blob);
    if p.devmode.is_none() {
        sink.log(Level::Warn, trf!("{name}: sterownik nie zwrócił ustawień wydruku", "{name}: the driver returned no print settings"));
    }
    match h.permissions() {
        Ok(Some((aces, skipped))) => {
            p.permissions = Some(aces);
            if skipped > 0 {
                sink.log(Level::Warn, trf!("{name}: pominięto nietypowe wpisy uprawnień: {skipped}", "{name}: unusual permission entries skipped: {skipped}"));
            }
        }
        Ok(None) => {}
        Err(e) => sink.log(Level::Warn, trf!("{name}: nie odczytano uprawnień: {e}", "{name}: permissions could not be read: {e}")),
    }
    p.data = h.data().map_err(|e| e.context(tr!("konfiguracja sterownika", "driver configuration")))?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct Summary {
    pub saved: usize,
    pub failed: Vec<String>,
    pub drivers_missing: Vec<String>,
    pub size: u64,
}

pub fn create(names: &[String], path: &Path, include_drivers: bool, sink: &dyn Sink) -> Result<Summary> {
    let all_ports = ports::all()?;
    let raw = spooler::printers()?;
    let all_drivers = spooler::drivers()?;
    let mut sum = Summary::default();
    let mut m = Manifest {
        format: FORMAT_ID.into(),
        format_version: FORMAT_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        created: now(),
        source: system_info(),
        ..Default::default()
    };
    // Program magazynowy zwykle drukuje z konta usługi, a ono może mieć własne ustawienia wydruku.
    let me = current_user_sid().unwrap_or_default();
    let accounts: Vec<_> = loaded_accounts()
        .into_iter()
        .filter(|s| *s != me)
        .map(|s| (crate::security::name_of(&s), s))
        .map(|(n, s)| (s.clone(), n, account_devmodes(&s)))
        .filter(|a| !a.2.is_empty())
        .collect();
    for (sid, account, settings) in &accounts {
        let (n, who) = (settings.len(), if account.is_empty() { sid } else { account });
        sink.log(Level::Info, trf!("Konto {who} ma własne ustawienia wydruku dla {n} drukarek", "Account {who} has its own print settings for {n} printers"));
    }
    let mut steps = names.len() + 2;
    let mut step = 0;

    for name in names {
        step += 1;
        sink.progress(step, steps);
        let Some(RawPrinter { printer, devmode }) = raw.iter().find(|r| r.printer.name == *name) else {
            sum.failed.push(name.clone());
            sink.log(Level::Error, trf!("{name}: drukarka już nie istnieje", "{name}: the printer no longer exists"));
            continue;
        };
        let port = all_ports.iter().find(|p| p.name == printer.port);
        let mut p = Printer { kind: classify(printer, port.map_or("", |p| p.monitor.as_str())), ..printer.clone() };
        if p.kind == Kind::Unsupported {
            sum.failed.push(name.clone());
            sink.log(Level::Error, trf!("{name}: tego rodzaju drukarki nie da się przenieść", "{name}: this kind of printer cannot be moved"));
            continue;
        }
        if p.kind != Kind::Connection {
            if let Err(e) = read_details(&mut p, devmode.clone(), sink) {
                sum.failed.push(name.clone());
                sink.log(Level::Error, trf!("{name}: {e}", "{name}: {e}"));
                continue;
            }
            // Pula drukarek: kilka portów rozdzielonych przecinkami.
            for pn in p.port.split(',').map(str::trim) {
                if m.ports.iter().any(|x| x.name == pn) {
                    continue;
                }
                match all_ports.iter().find(|x| x.name == pn) {
                    Some(x) => m.ports.push(x.clone()),
                    None => m.ports.push(Port { name: pn.into(), ..Default::default() }),
                }
            }
        }
        for (sid, account, settings) in &accounts {
            if let Some((_, d)) = settings.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
                p.account_devmodes.push(AccountDevmode { sid: sid.clone(), account: account.clone(), devmode: Blob(d.clone()) });
            }
        }
        sink.log(Level::Ok, trf!("{name}: odczytano ustawienia", "{name}: settings read"));
        m.printers.push(p);
    }
    if m.printers.is_empty() {
        return Err(Error::msg(tr!("Nie udało się odczytać żadnej z wybranych drukarek.", "None of the selected printers could be read.")));
    }

    match spooler::user_forms() {
        Ok(f) => m.forms = f,
        Err(e) => sink.log(Level::Warn, trf!("Nie odczytano własnych rozmiarów papieru: {e}", "Custom paper sizes could not be read: {e}")),
    }

    // Sterowniki wybranych drukarek we wszystkich architekturach (serwer może mieć też x86 dla klientów).
    let mut w = Writer::create(path)?;
    let needed: Vec<_> = all_drivers.iter().filter(|d| m.printers.iter().any(|p| p.kind != Kind::Connection && p.driver == d.driver.name)).collect();
    steps += needed.len();
    let mut packages: BTreeMap<String, String> = BTreeMap::new();
    for d in needed {
        step += 1;
        sink.progress(step, steps);
        let mut drv = d.driver.clone();
        let label = format!("{} [{}]", drv.name, drv.environment);
        if include_drivers {
            let inf = Path::new(&d.inf_path);
            let r = if let Some(id) = packages.get(&d.inf_path.to_lowercase()).filter(|_| !d.inf_path.is_empty()) {
                Ok(id.clone())
            } else if in_driver_store(&d.inf_path) && inf.is_file() {
                let id = inf.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().into_owned();
                w.add_package(inf, &id).map(|p| {
                    m.packages.push(p);
                    packages.insert(d.inf_path.to_lowercase(), id.clone());
                    id
                })
            } else {
                let f = &d.files;
                let mut list = vec![f.driver_path.clone(), f.data_file.clone(), f.config_file.clone(), f.help_file.clone()];
                list.extend(f.dependent.iter().cloned());
                let id = format!("legacy-{}", m.packages.len() + 1);
                w.add_legacy(&list, &id).map(|p| {
                    use crate::archive::base_name as b;
                    drv.legacy = Some(LegacyFiles {
                        driver_path: b(&f.driver_path),
                        data_file: b(&f.data_file),
                        config_file: b(&f.config_file),
                        help_file: b(&f.help_file),
                        dependent: f.dependent.iter().map(|s| b(s)).collect(),
                    });
                    m.packages.push(p);
                    sink.log(Level::Warn, trf!("{label}: stary sterownik bez pakietu INF, przywrócenie może wymagać instalatora producenta", "{label}: old driver without an INF package; restoring may need the vendor's installer"));
                    id
                })
            };
            match r {
                Ok(id) => {
                    drv.package = Some(id);
                    let v = format_driver_version(drv.driver_version);
                    sink.log(Level::Ok, trf!("Sterownik {label} {v}: dołączono", "Driver {label} {v}: included"));
                }
                Err(e) => {
                    sum.drivers_missing.push(drv.name.clone());
                    sink.log(Level::Error, trf!("Sterownik {label}: nie dołączono plików: {e}", "Driver {label}: files not included: {e}"));
                }
            }
        }
        m.drivers.push(drv);
    }

    step += 1;
    sink.progress(step, steps);
    sink.log(Level::Info, tr!("Zapisuję i sprawdzam sumy kontrolne…", "Saving and verifying checksums…").into());
    w.finish(&m)?;
    sum.saved = m.printers.len();
    sum.size = std::fs::metadata(path)?.len();
    sink.progress(steps, steps);
    Ok(sum)
}

fn in_driver_store(p: &str) -> bool {
    p.to_lowercase().contains("\\driverstore\\filerepository\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        let p = |name: &str, driver: &str, attributes| Printer { name: name.into(), driver: driver.into(), attributes, ..Default::default() };
        assert_eq!(classify(&p("Zebra", "ZDesigner QLn320", 0x40), "Standard TCP/IP Port"), Kind::Normal);
        assert_eq!(classify(&p("PDF", "Microsoft Print To PDF", 0x40), "Local Port"), Kind::System);
        assert_eq!(classify(&p("\\\\srv\\a", "X", 0x10), ""), Kind::Connection);
        assert_eq!(classify(&p("Zebra (przekierowane 2)", "X", 0x8040), ""), Kind::Unsupported);
        assert_eq!(classify(&p("OneNote", "Y", 0x40), "Virtual Monitor"), Kind::Unsupported);
    }
}
