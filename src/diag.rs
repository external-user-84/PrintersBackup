//! Raport diagnostyczny. Wyłącznie odczyt; wynik to jeden plik tekstowy dla autora programu.
//! Treść jest po angielsku i ma stały układ, żeby raporty z różnych serwerów dało się porównywać.
use crate::backup::{self, Level, Sink};
use crate::model::*;
use crate::spooler::{self, PrinterHandle};
use crate::winutil::*;
use crate::{compat, ports, tr};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

const PRINT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Print";

struct Report {
    text: String,
    errors: Vec<String>,
}

impl Report {
    fn line(&mut self, s: impl AsRef<str>) {
        self.text.push_str(s.as_ref());
        self.text.push_str("\r\n");
    }
    fn error(&mut self, s: String) {
        self.line(format!("  !! ERROR {s}"));
        self.errors.push(s);
    }
    fn section(&mut self, name: &str, f: impl FnOnce(&mut Report)) {
        self.line(format!("\r\n==== {name}"));
        let t = Instant::now();
        f(self);
        self.line(format!("---- {name}: {} ms", t.elapsed().as_millis()));
    }
}

/// Serwer, na który trafi kopia; pozwala ocenić sterowniki jeszcze przed migracją.
fn server_2025() -> SystemInfo {
    SystemInfo { major: 10, minor: 0, build: 26100, product_type: 3, environment: "Windows x64".into(), ..Default::default() }
}

/// Zwraca liczbę błędów odczytu zapisanych w raporcie.
pub fn write(path: &Path, sink: &dyn Sink) -> Result<usize> {
    let (text, errors) = build(sink);
    std::fs::write(path, format!("\u{feff}{text}")).map_err(|e| Error::from(e).context(path.display()))?;
    Ok(errors)
}

pub fn build(sink: &dyn Sink) -> (String, usize) {
    let mut r = Report { text: String::new(), errors: Vec::new() };
    let os = system_info();
    r.line(format!("PrintersBackup {} diagnostic report, {}", env!("CARGO_PKG_VERSION"), now()));
    r.line("Read-only. SNMP community names are masked. Contains printer names, IP addresses and account names.");

    r.section("SYSTEM", |r| {
        r.line(format!("computer      {}", os.computer));
        r.line(format!("os            {} | {}.{}.{} | product type {} (1=workstation 2=DC 3=server)", os.os_name, os.major, os.minor, os.build, os.product_type));
        r.line(format!("environment   {} (this process: {})", os.environment, process_environment()));
        r.line(format!("elevated      {}", is_elevated()));
        r.line(format!("machine sid   {}", if os.machine_sid.is_empty() { "?" } else { "resolved" }));
        r.line(format!("default       {:?}", spooler::default_printer()));
        for env in [os.environment.as_str(), "Windows NT x86"] {
            match spooler::driver_directory(env) {
                Ok(d) => r.line(format!("driver dir    [{env}] {d}")),
                Err(e) => r.error(format!("driver dir [{env}]: {e}")),
            }
        }
    });

    r.section("PRINT REGISTRY SETTINGS", |r| {
        for k in [
            PRINT_KEY.to_string(),
            format!("{PRINT_KEY}\\Printers"),
            r"SOFTWARE\Policies\Microsoft\Windows NT\Printers".into(),
            r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\PointAndPrint".into(),
            r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\PackagePointAndPrint".into(),
            r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\RPC".into(),
            r"SOFTWARE\Policies\Microsoft\Windows NT\Printers\WPP".into(),
        ] {
            let v = reg_values(&k);
            if !v.is_empty() {
                r.line(format!("[HKLM\\{k}]"));
            }
            for (n, t, d) in v {
                r.line(format!("  {n} = {}", show_value(t, &d)));
            }
        }
    });

    r.section("PORT MONITORS", |r| match spooler::monitors() {
        Ok(v) => v.iter().for_each(|(n, e, d)| r.line(format!("  {n} | {e} | {d}"))),
        Err(e) => r.error(format!("EnumMonitors: {e}")),
    });

    r.section("PRINT PROCESSORS", |r| match spooler::print_processors(&os.environment) {
        Ok(v) => v.iter().for_each(|n| r.line(format!("  {n}"))),
        Err(e) => r.error(format!("EnumPrintProcessors: {e}")),
    });

    // Oprogramowanie producentów może trzymać ustawienia poza buforem wydruku.
    r.section("VENDOR SOFTWARE KEYS", |r| {
        const VENDORS: [&str; 9] = ["zebra", "seagull", "euro plus", "nicelabel", "hewlett", "hp", "bartender", "eltron", "loftware"];
        for root in [r"SOFTWARE", r"SOFTWARE\WOW6432Node"] {
            for k in reg_subkeys(root) {
                let low = k.to_lowercase();
                if VENDORS.iter().any(|v| if *v == "hp" { low == "hp" } else { low.contains(v) }) {
                    r.line(format!("  HKLM\\{root}\\{k}: {}", reg_subkeys(&format!("{root}\\{k}")).join(" | ")));
                }
            }
        }
    });

    r.section("PORT MONITOR CONFIGURATION", |r| {
        for m in reg_subkeys(ports::MONITORS_KEY) {
            if !["Local Port", "Standard TCP/IP Port", "USB Monitor", "Appmon"].contains(&m.as_str()) {
                dump_key(r, &format!("{}\\{m}", ports::MONITORS_KEY), 0);
            }
        }
    });

    r.section("SEAGULL DRIVER SETTINGS OUTSIDE THE SPOOLER", |r| {
        dump_key(r, r"SOFTWARE\Seagull Scientific\Drivers", 0);
    });

    // Konto usługi, z którego drukuje np. system magazynowy, może mieć własne ustawienia.
    r.section("PER-ACCOUNT PRINT SETTINGS", |r| {
        for sid in loaded_accounts() {
            let v = account_devmodes(&sid);
            r.line(format!("  {} {sid}: {} printers", crate::security::name_of(&sid), v.len()));
            for (n, d) in v {
                r.line(format!("      {n:?}: {}", show_devmode(Some(&d))));
            }
        }
    });

    let all_ports = ports::all();
    let mut monitor_of = BTreeMap::new();
    r.section("PORTS", |r| match &all_ports {
        Err(e) => r.error(format!("EnumPorts: {e}")),
        Ok(v) => {
            r.line(format!("count {}", v.len()));
            for p in v {
                monitor_of.insert(p.name.clone(), p.monitor.clone());
                let mut s = format!("  {:?} | monitor {:?} | {:?}", p.name, p.monitor, p.description);
                if let Some(t) = &p.tcp {
                    let proto = match t.protocol { 1 => "RAW", 2 => "LPR", _ => "?" };
                    let community = if t.snmp_community.eq_ignore_ascii_case("public") { "public" } else if t.snmp_community.is_empty() { "empty" } else { "***custom***" };
                    let _ = write!(
                        s,
                        " | {proto} {}:{} queue={:?} bytecount={} snmp={} community={community} index={} mib={}",
                        t.host, t.port_number, t.queue, t.double_spool, t.snmp_enabled, t.snmp_index, t.mib_index
                    );
                }
                r.line(s);
                let hint = if p.suggested_host.is_empty() { String::new() } else { format!(", detected address {}", p.suggested_host) };
                r.line(format!("      restore: {}{hint}", plan(p)));
            }
        }
    });

    let printers = spooler::printers();
    let used = |d: &str| printers.as_ref().map_or(0, |v| v.iter().filter(|p| p.printer.driver == d).count());

    r.section("DRIVERS", |r| match spooler::drivers() {
        Err(e) => r.error(format!("EnumPrinterDrivers: {e}")),
        Ok(v) => {
            r.line(format!("count {}", v.len()));
            for (i, d) in v.iter().enumerate() {
                sink.progress(i, v.len() * 2);
                describe_driver(r, d, used(&d.driver.name));
            }
        }
    });

    r.section("CUSTOM FORMS (1/1000 mm)", |r| match spooler::user_forms() {
        Ok(v) => {
            r.line(format!("count {}", v.len()));
            v.iter().for_each(|f| r.line(format!("  {:?} size {:?} area {:?}", f.name, f.size, f.area)));
        }
        Err(e) => r.error(format!("EnumForms: {e}")),
    });

    r.section("PRINTERS", |r| match &printers {
        Err(e) => r.error(format!("EnumPrinters: {e}")),
        Ok(v) => {
            r.line(format!("count {}", v.len()));
            for (i, p) in v.iter().enumerate() {
                sink.progress(v.len() + i, v.len() * 2);
                describe_printer(r, &p.printer, p.devmode.as_deref(), monitor_of.get(&p.printer.port).map_or("", |s| s));
            }
        }
    });

    r.line(format!("\r\n==== SUMMARY: {} error(s)", r.errors.len()));
    for e in r.errors.clone() {
        r.line(format!("  {e}"));
    }
    sink.progress(1, 1);
    let n = r.errors.len();
    if n > 0 {
        sink.log(Level::Warn, tr!("Raport zawiera błędy odczytu; szczegóły są w pliku.", "The report contains read errors; see the file.").into());
    }
    (r.text, n)
}

fn plan(p: &Port) -> &'static str {
    match ports::resolve(p, &[]) {
        ports::Resolution::Use(_) => "existing",
        ports::Resolution::CreateTcp(..) => "create TCP/IP port",
        ports::Resolution::CreateLocal(_) => "create local port",
        ports::Resolution::NeedsChoice => "MANUAL (USB/WSD/vendor monitor)",
    }
}

fn describe_driver(r: &mut Report, d: &spooler::RawDriver, used: usize) {
    let x = &d.driver;
    r.line(format!("* {:?} [{}] v{} {} | used by {used}", x.name, x.environment, x.version, format_driver_version(x.driver_version)));
    r.line(format!("    provider {:?} manufacturer {:?} processor {:?} language monitor {:?} datatype {:?}", x.provider, x.manufacturer, x.print_processor, x.monitor, x.default_datatype));
    let f = &d.files;
    r.line(format!("    driver {:?} data {:?} config {:?} dependent files {}", base(&f.driver_path), base(&f.data_file), base(&f.config_file), f.dependent.len()));
    if d.inf_path.is_empty() {
        r.line("    inf: NONE (legacy driver without a package)");
        return;
    }
    r.line(format!("    inf {}", d.inf_path));
    let inf = Path::new(&d.inf_path);
    match std::fs::read(inf) {
        Err(e) => r.error(format!("{:?}: INF unreadable: {e}", x.name)),
        Ok(b) => {
            let t = compat::inf_targets(&compat::decode_text(&b));
            let verdict = if x.environment == "Windows x64" { compat::supports(&t, &server_2025()).to_string() } else { "n/a".into() };
            r.line(format!("    targets {t:?} | fits Server 2025 x64: {verdict}"));
        }
    }
    let (mut n, mut size, mut bad) = (0, 0, Vec::new());
    if let Some(dir) = inf.parent() {
        scan_dir(dir, &mut n, &mut size, &mut bad);
    }
    r.line(format!("    package {n} files, {:.1} MB, unreadable {}", size as f64 / 1048576.0, bad.len()));
    for b in bad {
        r.error(format!("{:?}: {b}", x.name));
    }
}

fn base(p: &str) -> String {
    crate::archive::base_name(p)
}

fn scan_dir(dir: &Path, n: &mut usize, size: &mut u64, bad: &mut Vec<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => return bad.push(format!("{}: {e}", dir.display())),
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            scan_dir(&p, n, size, bad);
        } else {
            *n += 1;
            *size += e.metadata().map_or(0, |m| m.len());
            if let Err(e) = std::fs::File::open(&p) {
                bad.push(format!("{}: {e}", p.display()));
            }
        }
    }
}

fn describe_printer(r: &mut Report, p: &Printer, enum_devmode: Option<&[u8]>, monitor: &str) {
    r.line(format!("* {:?} | {:?} | default {}", p.name, backup::classify(p, monitor), p.is_default));
    r.line(format!("    driver {:?} port {:?} monitor {monitor:?}", p.driver, p.port));
    r.line(format!("    share {:?} location {:?} comment {:?} separator {:?}", p.share_name, p.location, p.comment, p.separator_file));
    r.line(format!("    processor {:?} datatype {:?} parameters {:?}", p.print_processor, p.datatype, p.parameters));
    r.line(format!("    attributes 0x{:x} priority {}/{} hours {}-{}", p.attributes, p.priority, p.default_priority, p.start_time, p.until_time));
    let h = match PrinterHandle::open(Some(&p.name), 0x2_0008) {
        Ok(h) => h,
        Err(e) => {
            r.error(format!("{:?}: OpenPrinter with READ_CONTROL: {e}", p.name));
            match PrinterHandle::open(Some(&p.name), 0x8) {
                Ok(h) => h,
                Err(e) => return r.error(format!("{:?}: OpenPrinter: {e}", p.name)),
            }
        }
    };
    let global = h.devmode(8);
    r.line(format!("    devmode(list) {}", show_devmode(enum_devmode)));
    r.line(format!("    devmode(all users) {}", show_devmode(global.as_deref())));
    let user = h.devmode(9);
    r.line(format!("    devmode(this user) {}", if user == global { "same".into() } else { show_devmode(user.as_deref()) }));
    if let Some(g) = &global {
        // Czy sterownik przyjmuje własne ustawienia bez zmian: od tego zależy odtworzenie 1:1.
        match h.merge_devmode(&p.name, g) {
            Ok(m) if m == *g => r.line("    driver round trip: identical"),
            Ok(m) => {
                let diff = m.iter().zip(g).filter(|(a, b)| a != b).count();
                r.line(format!("    driver round trip: {} -> {} bytes, {diff} differ", g.len(), m.len()));
            }
            Err(e) => r.error(format!("{:?}: DocumentProperties: {e}", p.name)),
        }
    }
    match h.permissions() {
        Ok(Some((a, skipped))) => {
            r.line(format!("    permissions {} entries, unusual {skipped}", a.len()));
            for x in a {
                r.line(format!("      {} 0x{:x} flags 0x{:x} {} {}", if x.allow { "allow" } else { "deny " }, x.mask, x.flags, if x.account.is_empty() { "?" } else { &x.account }, x.sid));
            }
        }
        Ok(None) => r.line("    permissions: none returned"),
        Err(e) => r.error(format!("{:?}: permissions: {e}", p.name)),
    }
    match h.data() {
        Err(e) => r.error(format!("{:?}: driver data: {e}", p.name)),
        Ok(v) => {
            r.line(format!("    driver data {} values, {} bytes", v.len(), v.iter().map(|d| d.data.0.len()).sum::<usize>()));
            let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for d in &v {
                by.entry(&d.key).or_default().push(format!("{}:{}:{}", d.name, d.reg_type, d.data.0.len()));
            }
            for (k, names) in by {
                r.line(format!("      [{k}] {}", names.join(", ")));
            }
        }
    }
}

fn show_devmode(b: Option<&[u8]>) -> String {
    let Some(b) = b else { return "NONE".into() };
    let Some((size, extra)) = spooler::devmode_sizes(b) else { return format!("INVALID ({} bytes)", b.len()) };
    let u = |o: usize| b.get(o..o + 2).map_or(0, |x| u16::from_le_bytes([x[0], x[1]]));
    let s = |o: usize| b.get(o..o + 64).map_or(String::new(), |x| from_buf(&x.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()));
    let i = |o| u(o) as i16;
    format!(
        "{size}+{extra} bytes, spec 0x{:x} driver 0x{:x} fields 0x{:x} | orientation {} paper {} length {} width {} copies {} quality {}x{} color {} duplex {} form {:?}",
        u(64), u(66), u32::from(u(72)) | u32::from(u(74)) << 16, i(76), i(78), i(80), i(82), i(86), i(90), i(96), i(92), i(94), s(102)
    )
}

/// Drzewo klucza HKLM. Wartości, które z nazwy wyglądają na tajne, są maskowane.
fn dump_key(r: &mut Report, path: &str, depth: usize) {
    let pad = "  ".repeat(depth + 1);
    let values = reg_values(path);
    let subkeys = reg_subkeys(path);
    if values.is_empty() && subkeys.is_empty() {
        return;
    }
    r.line(format!("{pad}[{}]", path.rsplit('\\').next().unwrap_or(path)));
    for (n, t, d) in values {
        let low = n.to_lowercase();
        let secret = ["pass", "community", "secret", "token", "pin", "licen", "serial", "credential"].iter().any(|s| low.contains(s));
        r.line(format!("{pad}  {n} = {}", if secret { "***".into() } else { show_value(t, &d) }));
    }
    for (i, k) in subkeys.iter().enumerate() {
        if depth >= 5 || i >= 80 {
            r.line(format!("{pad}  ... {} more keys", subkeys.len() - i));
            break;
        }
        dump_key(r, &format!("{path}\\{k}"), depth + 1);
    }
}

/// Tekst wartości rejestru; dane binarne tylko jako rozmiar.
fn show_value(t: u32, d: &[u8]) -> String {
    match (t, d.len()) {
        (4, 4) => format!("0x{:x}", u32::from_le_bytes([d[0], d[1], d[2], d[3]])),
        (1 | 2, _) => format!("{:?}", reg_text(d)),
        _ => format!("(type {t}, {} bytes)", d.len()),
    }
}
