//! Przywracanie drukarek z kopii.
use crate::archive::Reader;
use crate::backup::{self, Level, Sink};
use crate::model::*;
use crate::ports::{self, Resolution};
use crate::spooler::{self, PrinterHandle, RawDriver};
use crate::winutil::*;
use crate::{compat, security, tr, trf};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Printing::*;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ};

/// Port zastępczy, gdy właściwego nie da się utworzyć. Zadania czekają w kolejce, zamiast ginąć.
const PLACEHOLDER_PORT: &str = "LPT1:";

/// Stan komputera, na który przywracamy.
pub struct Target {
    pub system: SystemInfo,
    pub printers: Vec<Printer>,
    pub ports: Vec<Port>,
    pub drivers: Vec<RawDriver>,
}

impl Target {
    pub fn load() -> Result<Self> {
        #[cfg(feature = "demo")]
        if true {
            return Ok(crate::demo::target());
        }
        let (printers, ports) = backup::scan()?;
        Ok(Target { system: system_info(), printers, ports, drivers: spooler::drivers()? })
    }

    pub fn has_printer(&self, name: &str) -> bool {
        self.printers.iter().any(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn driver(&self, name: &str) -> Option<&Driver> {
        self.drivers.iter().map(|d| &d.driver).find(|d| d.name.eq_ignore_ascii_case(name) && d.environment == self.system.environment)
    }

    /// Nazwy sterowników, które można wskazać jako zamiennik.
    pub fn driver_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.drivers.iter().filter(|d| d.driver.environment == self.system.environment).map(|d| d.driver.name.clone()).collect();
        v.sort_by_key(|n| n.to_lowercase());
        v
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverState {
    /// Ta sama wersja jest już zainstalowana.
    Same,
    /// Zainstalowana jest nowsza; zostaje, a ustawienia dopasuje sterownik.
    Newer,
    /// Zostanie zainstalowany z kopii.
    Install,
    /// Pakiet nie przewiduje tej wersji Windows.
    Incompatible,
    /// Kopia nie zawiera plików sterownika dla tej architektury.
    Missing,
}

pub fn driver_state(m: &Manifest, name: &str, t: &Target) -> DriverState {
    let wanted = m.drivers.iter().find(|d| d.name == name && d.environment == t.system.environment);
    let installed = t.driver(name);
    if let Some(i) = installed {
        let v = wanted.map_or(0, |w| w.driver_version);
        if i.driver_version == v {
            return DriverState::Same;
        }
        if i.driver_version > v {
            return DriverState::Newer;
        }
    }
    let Some(w) = wanted else { return DriverState::Missing };
    let package = w.package.as_ref().and_then(|id| m.packages.iter().find(|p| p.id == *id));
    match package {
        Some(p) if compat::supports(&p.targets, &t.system) => DriverState::Install,
        Some(_) if installed.is_none() => DriverState::Incompatible,
        _ if installed.is_some() => DriverState::Newer,
        None if is_microsoft(w) => DriverState::Install,
        _ => DriverState::Missing,
    }
}

fn is_microsoft(d: &Driver) -> bool {
    d.provider.eq_ignore_ascii_case("Microsoft")
}

/// Port proponowany użytkownikowi. Pusty tekst: trzeba go wskazać ręcznie.
pub fn proposed_port(p: &Printer, m: &Manifest, t: &Target) -> (String, bool) {
    let mut out = Vec::new();
    for name in p.port.split(',').map(str::trim) {
        let Some(port) = m.ports.iter().find(|x| x.name == name) else { return (String::new(), false) };
        if ports::resolve(port, &t.ports) == Resolution::NeedsChoice {
            return (port.suggested_host.clone(), false);
        }
        out.push(name);
    }
    (out.join(","), true)
}

#[derive(Clone, Debug)]
pub struct Job {
    /// Pozycja w `Manifest::printers`.
    pub index: usize,
    /// `None` = port z kopii; inaczej nazwa istniejącego portu albo adres drukarki.
    pub port: Option<String>,
    /// Zamiennik sterownika zainstalowany na tym komputerze.
    pub driver: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub overwrite: bool,
    pub shares: bool,
    pub permissions: bool,
    pub accounts: bool,
    pub default_printer: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub ok: Vec<String>,
    pub warned: Vec<String>,
    pub failed: Vec<String>,
    pub skipped: Vec<String>,
}

struct Ctx<'a> {
    m: Manifest,
    o: Options,
    t: Target,
    sink: &'a dyn Sink,
    window: isize,
    /// Porty już ustalone w tym przebiegu: tekst wejściowy → nazwa portu.
    ports_done: BTreeMap<String, String>,
    /// Konta, których rejestr nie jest załadowany → liczba drukarek.
    accounts_missing: BTreeMap<String, usize>,
}

pub fn run(file: &Path, jobs: &[Job], o: Options, window: isize, sink: &dyn Sink) -> Result<Report> {
    if cfg!(feature = "demo") {
        return Err(Error::msg("demo"));
    }
    if !is_elevated() {
        return Err(Error::msg(tr!("Przywracanie wymaga uprawnień administratora.", "Restoring requires administrator rights.")));
    }
    let mut reader = Reader::open(file)?;
    let mut c = Ctx { m: reader.manifest.clone(), o, t: Target::load()?, sink, window, ports_done: BTreeMap::new(), accounts_missing: BTreeMap::new() };
    if c.t.system.environment != process_environment() {
        return Err(Error::msg(tr!("Ten komputer ma inną architekturę niż program (ARM64/x64).", "This computer has a different architecture than the program (ARM64/x64).")));
    }
    let mut rep = Report::default();
    let mut todo = Vec::new();
    for j in jobs {
        let p = c.m.printers.get(j.index).ok_or_else(|| Error::win(ERROR_INVALID_DATA))?.clone();
        if !o.overwrite && c.t.has_printer(&p.name) {
            let n = &p.name;
            sink.log(Level::Info, trf!("{n}: już istnieje, pomijam", "{n}: already exists, skipped"));
            rep.skipped.push(p.name);
        } else {
            todo.push((j, p));
        }
    }

    safety_copy(&c, &todo, file)?;
    let steps = todo.len() * 2 + 2;
    install_drivers(&mut c, &mut reader, &todo, steps)?;
    add_forms(&c);

    for (i, (j, p)) in todo.iter().enumerate() {
        sink.progress(steps - todo.len() + i, steps);
        let name = &p.name;
        let mut notes = Vec::new();
        let r = if p.kind == Kind::Connection { connect(name) } else { restore_printer(&mut c, j, p, &mut notes) };
        match r {
            Err(e) => {
                sink.log(Level::Error, trf!("{name}: {e}", "{name}: {e}"));
                rep.failed.push(name.clone());
            }
            Ok(()) if notes.is_empty() => {
                sink.log(Level::Ok, trf!("{name}: przywrócona, zgodna z kopią", "{name}: restored, matches the backup"));
                rep.ok.push(name.clone());
            }
            Ok(()) => {
                for n in &notes {
                    sink.log(Level::Warn, format!("{name}: {n}"));
                }
                rep.warned.push(name.clone());
            }
        }
    }
    for (who, n) in &c.accounts_missing {
        sink.log(
            Level::Warn,
            trf!(
                "Konto {who} nie jest zalogowane, więc nie wgrano jego ustawień wydruku ({n} drukarek). Uruchom usługę lub zaloguj konto i przywróć ponownie z nadpisaniem.",
                "Account {who} is not signed in, so its print settings were not applied ({n} printers). Start the service or sign in, then restore again with overwrite."
            ),
        );
    }
    sink.progress(steps, steps);
    Ok(rep)
}

/// Przed nadpisaniem istniejących drukarek zapisuje ich obecny stan obok pliku kopii.
fn safety_copy(c: &Ctx, todo: &[(&Job, Printer)], file: &Path) -> Result<()> {
    let names: Vec<String> = c
        .t
        .printers
        .iter()
        .filter(|p| p.kind != Kind::Unsupported && p.kind != Kind::Connection && todo.iter().any(|(_, x)| x.name.eq_ignore_ascii_case(&p.name)))
        .map(|p| p.name.clone())
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    struct Quiet;
    impl Sink for Quiet {
        fn log(&self, _: Level, _: String) {}
        fn progress(&self, _: usize, _: usize) {}
    }
    let stamp = now().replace([' ', ':'], "-");
    let target = file.with_file_name(format!("PrintersBackup-{}-{stamp}.{FILE_EXT}", tr!("przed-nadpisaniem", "before-overwrite")));
    let s = backup::create(&names, &target, true, &Quiet).map_err(|e| e.context(tr!("Nie zapisano kopii bezpieczeństwa, więc niczego nie zmieniono", "No safety copy was saved, so nothing was changed")))?;
    if s.saved < names.len() {
        let list = s.failed.join(", ");
        return Err(Error::msg(trf!("Nie udało się zapisać obecnego stanu drukarek: {list}. Niczego nie zmieniono.", "The current state of these printers could not be saved: {list}. Nothing was changed.")));
    }
    let shown = target.display();
    c.sink.log(Level::Info, trf!("Obecny stan nadpisywanych drukarek zapisano w {shown}", "Current state of overwritten printers saved to {shown}"));
    Ok(())
}

// ---------------------------------------------------------------- sterowniki

/// Katalog roboczy dostępny tylko dla administratorów, żeby nikt nie podmienił plików sterownika.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create() -> Result<Self> {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = PathBuf::from(format!("{root}\\Temp\\PrintersBackup-{}-{nanos:x}", std::process::id()));
        let sd = security::Descriptor::from_sddl("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: 0 };
        let w = wide(&dir.to_string_lossy());
        if unsafe { CreateDirectoryW(w.as_ptr(), &sa) } == 0 {
            return Err(Error::last().context(dir.display()));
        }
        Ok(WorkDir(dir))
    }
}
impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install_drivers(c: &mut Ctx, reader: &mut Reader, todo: &[(&Job, Printer)], steps: usize) -> Result<()> {
    let used: BTreeSet<&str> = todo.iter().filter(|(j, p)| j.driver.is_none() && p.kind != Kind::Connection).map(|(_, p)| p.driver.as_str()).collect();
    let native = c.t.system.environment.clone();
    let mut list: Vec<Driver> = Vec::new();
    for d in c.m.drivers.iter().filter(|d| used.contains(d.name.as_str())) {
        let label = format!("{} [{}]", d.name, d.environment);
        if d.environment == native {
            match driver_state(&c.m, &d.name, &c.t) {
                DriverState::Same => c.sink.log(Level::Info, trf!("Sterownik {label}: już zainstalowany w tej samej wersji", "Driver {label}: same version already installed")),
                DriverState::Newer => c.sink.log(Level::Info, trf!("Sterownik {label}: zostaje obecna wersja z tego komputera", "Driver {label}: keeping this computer's version")),
                _ => list.push(d.clone()),
            }
        } else if !c.t.drivers.iter().any(|x| x.driver.name == d.name && x.driver.environment == d.environment) {
            list.push(d.clone());
        }
    }
    // Najpierw architektura serwera, potem dodatkowe sterowniki dla klientów.
    list.sort_by_key(|d| d.environment != native);
    if list.is_empty() {
        return Ok(());
    }
    let work = WorkDir::create()?;
    let mut extracted: BTreeMap<String, (PathBuf, Package)> = BTreeMap::new();
    let n = list.len();
    for (i, d) in list.iter().enumerate() {
        c.sink.progress(1 + i * todo.len() / n, steps);
        let label = format!("{} [{}]", d.name, d.environment);
        let files = match &d.package {
            None => Ok(None),
            Some(id) => match extracted.get(id) {
                Some(x) => Ok(Some(x.clone())),
                None => {
                    let dir = work.0.join(format!("p{}", extracted.len()));
                    std::fs::create_dir_all(&dir).map_err(Error::from).and_then(|_| reader.extract(id, &dir)).map(|p| {
                        extracted.insert(id.clone(), (dir.clone(), p.clone()));
                        Some((dir, p))
                    })
                }
            },
        };
        match files.and_then(|f| install_driver(d, f, c.window)) {
            Ok(()) => {
                let v = format_driver_version(d.driver_version);
                c.sink.log(Level::Ok, trf!("Sterownik {label} {v}: zainstalowano", "Driver {label} {v}: installed"));
            }
            Err(e) if d.environment != native => {
                c.sink.log(Level::Warn, trf!("Sterownik {label} (dla innych komputerów): {e}", "Driver {label} (for other computers): {e}"));
            }
            Err(e) => c.sink.log(Level::Error, trf!("Sterownik {label}: {e}", "Driver {label}: {e}")),
        }
    }
    c.t.drivers = spooler::drivers()?;
    Ok(())
}

fn hresult(r: i32) -> Result<()> {
    if r >= 0 {
        return Ok(());
    }
    let r = r as u32;
    // 0x8007xxxx to zwykły błąd Win32 opakowany w HRESULT.
    Err(Error::win(if r >> 16 == 0x8007 { r & 0xffff } else { r }))
}

fn install_driver(d: &Driver, files: Option<(PathBuf, Package)>, window: isize) -> Result<()> {
    let (name, env) = (wide(&d.name), wide(&d.environment));
    let install = |inf: *const u16| hresult(unsafe { InstallPrinterDriverFromPackageW(null(), inf, name.as_ptr(), env.as_ptr(), 0) });
    let builtin = is_microsoft(d);
    if builtin && install(null()).is_ok() {
        return Ok(());
    }
    let Some((dir, p)) = files else {
        return if builtin { install(null()) } else { Err(Error::msg(tr!("kopia nie zawiera plików sterownika", "the backup has no driver files"))) };
    };
    if let Some(l) = &d.legacy {
        return install_legacy(d, l, &dir);
    }
    let inf = wide(&dir.join(crate::archive::safe_relative(&p.inf)?).to_string_lossy());
    let mut dest = vec![0u16; 1024];
    let mut upload = |flags: u32, w: HWND| {
        let mut n = dest.len() as u32;
        hresult(unsafe { UploadPrinterDriverPackageW(null(), inf.as_ptr(), env.as_ptr(), flags, w, dest.as_mut_ptr(), &mut n) })
    };
    // Po cichu; gdy Windows musi zapytać o zaufanie do wydawcy, druga próba pokaże pytanie.
    if let Err(first) = upload(UPDP_SILENT_UPLOAD, null_mut()) {
        if window == 0 {
            return Err(first);
        }
        upload(0, window as HWND)?;
    }
    install(dest.as_ptr())
}

fn install_legacy(d: &Driver, l: &LegacyFiles, dir: &Path) -> Result<()> {
    let full = |f: &str| -> Result<Vec<u16>> { if f.is_empty() { Ok(vec![0]) } else { Ok(wide(&dir.join(crate::archive::safe_relative(f)?).to_string_lossy())) } };
    let (name, env, dt) = (wide(&d.name), wide(&d.environment), wide(&d.default_datatype));
    let (drv, data, conf, help) = (full(&l.driver_path)?, full(&l.data_file)?, full(&l.config_file)?, full(&l.help_file)?);
    let mut dep: Vec<u16> = Vec::new();
    for f in &l.dependent {
        dep.extend(full(f)?);
    }
    dep.push(0);
    let opt = |v: &Vec<u16>| if v.len() > 1 { v.as_ptr() as *mut u16 } else { null_mut() };
    let mut i: DRIVER_INFO_8W = unsafe { std::mem::zeroed() };
    i.cVersion = d.version;
    i.pName = opt(&name);
    i.pEnvironment = opt(&env);
    i.pDriverPath = opt(&drv);
    i.pDataFile = opt(&data);
    i.pConfigFile = opt(&conf);
    i.pHelpFile = opt(&help);
    i.pDependentFiles = opt(&dep);
    i.pDefaultDataType = opt(&dt);
    let ok = unsafe { AddPrinterDriverExW(null(), 8, (&raw const i).cast(), APD_COPY_ALL_FILES | APD_COPY_FROM_DIRECTORY) };
    if ok == 0 { Err(Error::last()) } else { Ok(()) }
}

fn add_forms(c: &Ctx) {
    if c.m.forms.is_empty() {
        return;
    }
    let existing = spooler::user_forms().unwrap_or_default();
    let server = match PrinterHandle::open(None, SERVER_ALL_ACCESS) {
        Ok(h) => h,
        Err(e) => return c.sink.log(Level::Warn, trf!("Nie dodano własnych rozmiarów papieru: {e}", "Custom paper sizes were not added: {e}")),
    };
    for f in &c.m.forms {
        let name = &f.name;
        match existing.iter().find(|x| x.name.eq_ignore_ascii_case(name)) {
            Some(x) if x.size == f.size && x.area == f.area => continue,
            Some(_) => {
                c.sink.log(Level::Warn, trf!("Rozmiar papieru „{name}” już istnieje z innymi wymiarami; zostawiam obecny", "Paper size \"{name}\" already exists with other dimensions; keeping the current one"));
                continue;
            }
            None => {}
        }
        let w = wide(name);
        let i = FORM_INFO_1W {
            Flags: FORM_USER,
            pName: w.as_ptr() as *mut u16,
            Size: SIZE { cx: f.size[0], cy: f.size[1] },
            ImageableArea: RECTL { left: f.area[0], top: f.area[1], right: f.area[2], bottom: f.area[3] },
        };
        if unsafe { AddFormW(server.0, 1, (&raw const i).cast()) } == 0 {
            let e = Error::last();
            c.sink.log(Level::Warn, trf!("Rozmiar papieru „{name}”: {e}", "Paper size \"{name}\": {e}"));
        } else {
            c.sink.log(Level::Ok, trf!("Rozmiar papieru „{name}”: dodano", "Paper size \"{name}\": added"));
        }
    }
}

// ---------------------------------------------------------------- drukarki

fn connect(name: &str) -> Result<()> {
    let n = wide(name);
    let i = PRINTER_CONNECTION_INFO_1W { dwFlags: 0, pszDriverName: null_mut() };
    if unsafe { AddPrinterConnection2W(null_mut(), n.as_ptr(), 1, (&raw const i).cast()) } == 0 { Err(Error::last()) } else { Ok(()) }
}

struct Fields<'a> {
    p: &'a Printer,
    port: &'a str,
    driver: &'a str,
    processor: &'a str,
    separator: &'a str,
    /// Nazwa udziału zostaje zapamiętana także wtedy, gdy udostępnianie jest wyłączone.
    share: &'a str,
    shared: bool,
    /// Bity udostępnienia i publikacji, które mają zostać.
    extra: u32,
}

fn with_info<R>(f: &Fields, go: impl FnOnce(&PRINTER_INFO_2W) -> R) -> R {
    let p = f.p;
    let w = |s: &str| wide(s);
    let (name, share, port, driver) = (w(&p.name), w(f.share), w(f.port), w(f.driver));
    let (comment, location, sep, proc_, dt, par) = (w(&p.comment), w(&p.location), w(f.separator), w(f.processor), w(&p.datatype), w(&p.parameters));
    let x = |v: &Vec<u16>| v.as_ptr() as *mut u16;
    let mut i: PRINTER_INFO_2W = unsafe { std::mem::zeroed() };
    i.pPrinterName = x(&name);
    i.pShareName = x(&share);
    i.pPortName = x(&port);
    i.pDriverName = x(&driver);
    i.pComment = x(&comment);
    i.pLocation = x(&location);
    i.pSepFile = x(&sep);
    i.pPrintProcessor = x(&proc_);
    i.pDatatype = x(&dt);
    i.pParameters = x(&par);
    // pDevMode zostaje puste: na tym poziomie zmieniałby preferencje konta, a nie ustawienia domyślne.
    i.Attributes = p.attributes & spooler::ATTR_RESTORABLE | 0x40 | f.extra | if f.shared { spooler::ATTR_SHARED } else { 0 };
    i.Priority = p.priority;
    i.DefaultPriority = p.default_priority;
    i.StartTime = p.start_time;
    i.UntilTime = p.until_time;
    go(&i)
}

fn restore_printer(c: &mut Ctx, j: &Job, p: &Printer, notes: &mut Vec<String>) -> Result<()> {
    let name = &p.name;
    let driver = j.driver.as_deref().unwrap_or(&p.driver);
    let same_driver = driver == p.driver;
    let installed = c.t.driver(driver).map(|d| d.driver_version).ok_or_else(|| {
        Error::msg(trf!("brak sterownika „{driver}”. Wskaż zamiennik albo zainstaluj sterownik producenta", "driver \"{driver}\" is not installed. Pick a replacement or install the vendor's driver"))
    })?;
    if !same_driver {
        notes.push(trf!("użyto zamiennego sterownika „{driver}”; ustawienia producenta trzeba sprawdzić ręcznie", "replacement driver \"{driver}\" used; check vendor-specific settings by hand"));
    }
    let port = get_port(c, j, p, notes);

    let separator = if p.separator_file.is_empty() || Path::new(&p.separator_file).is_file() {
        p.separator_file.as_str()
    } else {
        let f = &p.separator_file;
        notes.push(trf!("brak pliku strony rozdzielającej {f}", "separator page file {f} is missing"));
        ""
    };
    let existed = c.t.printers.iter().find(|x| x.name.eq_ignore_ascii_case(name)).cloned();
    let mut f = Fields { p, port: &port, driver, processor: &p.print_processor, separator, share: "", shared: false, extra: 0 };
    if let Some(e) = &existed {
        // Dopóki nie ustawiamy udostępniania z kopii, istniejące udostępnienie zostaje bez zmian.
        f.extra = e.attributes & spooler::ATTR_PUBLISHED;
        f.share = &e.share_name;
        f.shared = e.attributes & spooler::ATTR_SHARED != 0;
    }

    let h = match &existed {
        Some(_) => PrinterHandle::open(Some(name), PRINTER_ALL_ACCESS)?,
        None => {
            let mut r = add_printer(&f);
            if matches!(&r, Err(e) if e.code == ERROR_UNKNOWN_PRINTPROCESSOR) {
                let old = f.processor;
                notes.push(trf!("brak procesora wydruku {old}, użyto winprint", "print processor {old} is missing, winprint used"));
                f.processor = "winprint";
                r = add_printer(&f);
            }
            r.map_err(|e| e.context(tr!("nie utworzono drukarki", "the printer was not created")))?
        }
    };
    if existed.is_some() {
        with_info(&f, |i| unsafe { h.set(2, i) }).map_err(|e| e.context(tr!("nie zmieniono sterownika lub portu", "driver or port was not changed")))?;
    }

    // Konfiguracja sterownika (np. lista etykiet Zebry) ma sens tylko dla tego samego sterownika.
    if same_driver {
        let bad: Vec<&str> = p.data.iter().filter(|v| h.set_data(v).is_err()).map(|v| v.name.as_str()).collect();
        if !bad.is_empty() {
            let (n, all, list) = (bad.len(), p.data.len(), bad.iter().take(5).copied().collect::<Vec<_>>().join(", "));
            notes.push(trf!("nie zapisano {n} z {all} wartości konfiguracji sterownika ({list})", "{n} of {all} driver configuration values were not saved ({list})"));
        }
    }

    let backed_version = c.m.drivers.iter().find(|d| d.name == p.driver && d.environment == c.t.system.environment).map(|d| d.driver_version);
    let exact = same_driver && backed_version == Some(installed);
    let adapt = |raw: &[u8]| -> Result<Vec<u8>> {
        spooler::devmode_sizes(raw).ok_or_else(|| Error::win(ERROR_INVALID_DATA))?;
        if exact {
            Ok(raw.to_vec())
        } else if same_driver {
            h.merge_devmode(name, raw)
        } else {
            h.merge_devmode(name, &spooler::public_devmode(raw).ok_or_else(|| Error::win(ERROR_INVALID_DATA))?)
        }
    };
    with_info(&f, |i| unsafe { h.set(2, i) }).map_err(|e| e.context(tr!("nie zapisano ustawień drukarki", "printer settings were not saved")))?;
    // Ustawienia domyślne dla wszystkich kont, także usług.
    if let Some(b) = &p.devmode {
        if let Err(e) = adapt(&b.0).and_then(|d| set_devmode(&h, 8, &d)) {
            notes.push(trf!("nie odtworzono ustawień wydruku: {e}", "print settings were not restored: {e}"));
        }
    }

    let was_shared = p.attributes & spooler::ATTR_SHARED != 0;
    if c.o.shares {
        f.share = &p.share_name;
        f.shared = was_shared;
        if !p.share_name.is_empty() || existed.is_some() {
            if let Err(e) = with_info(&f, |i| unsafe { h.set(2, i) }) {
                let s = &p.share_name;
                notes.push(trf!("nie udostępniono jako „{s}”: {e}", "not shared as \"{s}\": {e}"));
            }
        }
    }
    if c.o.permissions {
        if let Some(a) = &p.permissions {
            set_permissions(c, &h, a, notes);
        }
    }
    if same_driver {
        restore_accounts(c, p, &h, &adapt, notes);
    }
    if c.o.default_printer && p.is_default {
        let n = wide(name);
        if unsafe { SetDefaultPrinterW(n.as_ptr()) } == 0 {
            let e = Error::last();
            notes.push(trf!("nie ustawiono jako domyślnej: {e}", "not set as default: {e}"));
        }
    }
    // Niektóre sterowniki (HP) przy zmianie ustawień czyszczą część swojej konfiguracji.
    if same_driver {
        let now = h.data().unwrap_or_default();
        for v in p.data.iter().filter(|v| !has_value(&now, v)) {
            let _ = h.set_data(v);
        }
    }
    drop(h);
    verify(p, &f, if exact { p.devmode.as_ref().map(|b| b.0.as_slice()) } else { None }, c.o, same_driver, notes)
}

fn add_printer(f: &Fields) -> Result<PrinterHandle> {
    let h = with_info(f, |i| unsafe { AddPrinterW(null(), 2, (i as *const PRINTER_INFO_2W).cast()) });
    if h.is_null() { Err(Error::last()) } else { Ok(PrinterHandle(PRINTER_HANDLE { Value: h })) }
}

fn get_port(c: &mut Ctx, j: &Job, p: &Printer, notes: &mut Vec<String>) -> String {
    let wanted: Vec<String> = match &j.port {
        Some(t) => vec![t.clone()],
        None => p.port.split(',').map(|s| s.trim().to_string()).collect(),
    };
    let mut out = Vec::new();
    for w in wanted {
        let key = format!("{}|{w}", j.port.is_some());
        if let Some(n) = c.ports_done.get(&key) {
            out.push(n.clone());
            continue;
        }
        let r = if j.port.is_some() {
            ports::from_user_text(&w, &c.t.ports)
        } else {
            let known = c.m.ports.iter().find(|x| x.name == w).cloned().unwrap_or(Port { name: w.clone(), ..Default::default() });
            Ok(ports::resolve(&known, &c.t.ports))
        };
        match r.and_then(|r| ports::create(&r).map(|n| (r, n))) {
            Ok((r, n)) => {
                if !matches!(r, Resolution::Use(_)) {
                    c.sink.log(Level::Ok, trf!("Port {n}: utworzono", "Port {n}: created"));
                    c.t.ports = ports::all().unwrap_or_default();
                }
                if j.port.is_none() && !n.eq_ignore_ascii_case(&w) {
                    notes.push(trf!("port {w} miał tu już inny adres, utworzono {n}", "port {w} already had another address here, created {n}"));
                }
                c.ports_done.insert(key, n.clone());
                out.push(n);
            }
            Err(e) => {
                notes.push(trf!("port {w}: {e}. Ustawiono {PLACEHOLDER_PORT}, wskaż właściwy port", "port {w}: {e}. Set to {PLACEHOLDER_PORT}, choose the right port"));
                return PLACEHOLDER_PORT.into();
            }
        }
    }
    out.join(",")
}

fn local_sid(name: &str, c: &Ctx) -> Option<String> {
    let full = format!("{}\\{name}", c.t.system.computer);
    security::account_sid(&full)
}

fn set_permissions(c: &Ctx, h: &PrinterHandle, aces: &[Ace], notes: &mut Vec<String>) {
    let (list, lost) = security::remap(aces, &c.m.source.machine_sid, &c.t.system.machine_sid, |n| local_sid(n, c));
    let lost: BTreeSet<String> = lost.into_iter().collect();
    if !lost.is_empty() {
        let l = lost.into_iter().collect::<Vec<_>>().join(", ");
        notes.push(trf!("pominięto uprawnienia kont lokalnych, których tu nie ma: {l}", "permissions skipped for local accounts missing here: {l}"));
    }
    if list.is_empty() {
        return;
    }
    let r = security::Descriptor::from_sddl(&security::to_sddl(&list)).and_then(|d| {
        let i = PRINTER_INFO_3 { pSecurityDescriptor: d.0 };
        unsafe { h.set(3, &i) }
    });
    if let Err(e) = r {
        notes.push(trf!("nie ustawiono uprawnień: {e}", "permissions were not set: {e}"));
    }
}

/// Poziom 8: ustawienia domyślne drukarki, poziom 9: preferencje bieżącego konta.
fn set_devmode(h: &PrinterHandle, level: u32, d: &[u8]) -> Result<()> {
    let mut a = spooler::to_aligned(d);
    // PRINTER_INFO_8 i PRINTER_INFO_9 mają identyczną budowę.
    let i = PRINTER_INFO_8W { pDevMode: a.as_mut_ptr().cast() };
    unsafe { h.set(level, &i) }
}

fn restore_accounts(c: &mut Ctx, p: &Printer, h: &PrinterHandle, adapt: &dyn Fn(&[u8]) -> Result<Vec<u8>>, notes: &mut Vec<String>) {
    if !c.o.accounts {
        return;
    }
    // Konto bez własnych ustawień w kopii ma widzieć domyślne, a nie pozostałość po nadpisanej drukarce.
    let own = match &p.user_devmode {
        Some(b) => Some(b),
        None if !spooler::same_settings(h.devmode(9).as_deref(), h.devmode(8).as_deref()) => p.devmode.as_ref(),
        None => None,
    };
    if let Some(b) = own {
        if let Err(e) = adapt(&b.0).and_then(|d| set_devmode(h, 9, &d)) {
            notes.push(trf!("nie odtworzono preferencji bieżącego użytkownika: {e}", "current user's preferences were not restored: {e}"));
        }
    }
    let prefix = format!("{}-", c.m.source.machine_sid);
    for a in &p.account_devmodes {
        let who = if a.account.is_empty() { &a.sid } else { &a.account };
        let local = prefix.len() > 1 && a.sid.starts_with(&prefix) && c.m.source.machine_sid != c.t.system.machine_sid;
        let sid = if local { local_sid(a.account.rsplit('\\').next().unwrap_or(""), c) } else { Some(a.sid.clone()) };
        match sid.filter(|s| account_loaded(s)) {
            None => *c.accounts_missing.entry(who.clone()).or_default() += 1,
            Some(s) => {
                if let Err(e) = adapt(&a.devmode.0).and_then(|d| set_account_devmode(&s, &p.name, &d)) {
                    notes.push(trf!("ustawienia konta {who}: {e}", "settings of account {who}: {e}"));
                }
            }
        }
    }
}

fn has_value(all: &[DataValue], v: &DataValue) -> bool {
    // Teksty mają parzystą liczbę bajtów; nadmiarowy bajt (sterowniki HP) Windows obcina przy zapisie.
    let text = matches!(v.reg_type, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ);
    let trim = |d: &[u8]| d[..if text { d.len() & !1 } else { d.len() }].to_vec();
    all.iter().any(|g| g.key.eq_ignore_ascii_case(&v.key) && g.name.eq_ignore_ascii_case(&v.name) && trim(&g.data.0) == trim(&v.data.0))
}

/// Odczytuje drukarkę od nowa i porównuje z kopią.
fn verify(p: &Printer, f: &Fields, devmode: Option<&[u8]>, o: Options, same_driver: bool, notes: &mut Vec<String>) -> Result<()> {
    let h = PrinterHandle::open(Some(&p.name), 0x2_0008)?;
    let now = spooler::read_printer(&h)?.printer;
    let mut diff = Vec::new();
    let mut cmp = |what: &str, a: &str, b: &str| {
        if a != b {
            diff.push(format!("{what}: „{b}” ≠ „{a}”"));
        }
    };
    cmp(tr!("nazwa", "name"), &p.name, &now.name);
    cmp(tr!("sterownik", "driver"), f.driver, &now.driver);
    cmp("port", f.port, &now.port);
    cmp(tr!("komentarz", "comment"), &p.comment, &now.comment);
    cmp(tr!("lokalizacja", "location"), &p.location, &now.location);
    cmp(tr!("procesor wydruku", "print processor"), f.processor, &now.print_processor);
    cmp(tr!("typ danych", "datatype"), &p.datatype, &now.datatype);
    cmp(tr!("priorytet", "priority"), &p.priority.to_string(), &now.priority.to_string());
    cmp(tr!("godziny", "hours"), &format!("{}-{}", p.start_time, p.until_time), &format!("{}-{}", now.start_time, now.until_time));
    let opts = |a: u32| format!("0x{:x}", a & spooler::ATTR_RESTORABLE);
    cmp(tr!("opcje kolejki", "queue options"), &opts(p.attributes), &opts(now.attributes));
    if o.shares && p.attributes & spooler::ATTR_SHARED != 0 {
        cmp(tr!("udział", "share"), &p.share_name, &now.share_name);
    }
    if let Some(d) = devmode {
        let got = h.devmode(8).unwrap_or_default();
        // Pierwsze 64 bajty to nazwa drukarki, którą bufor wydruku wpisuje sam.
        let same = got.len() == d.len() && got.get(64..) == d.get(64..);
        cmp(tr!("ustawienia wydruku", "print settings"), &summary(d), &if same { summary(d) } else { format!("{} *", summary(&got)) });
    }
    if same_driver {
        let got = h.data()?;
        let bad: Vec<&str> = p.data.iter().filter(|v| !has_value(&got, v)).map(|v| v.name.as_str()).collect();
        if !bad.is_empty() {
            cmp(tr!("konfiguracja sterownika", "driver configuration"), "", &bad.iter().take(6).copied().collect::<Vec<_>>().join(", "));
        }
    }
    if !diff.is_empty() {
        let d = diff.join("; ");
        notes.push(trf!("różnice względem kopii: {d}", "differences from the backup: {d}"));
    }
    Ok(())
}

fn summary(d: &[u8]) -> String {
    spooler::devmode_sizes(d).map_or_else(|| "?".into(), |(a, b)| format!("{a}+{b} B"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(targets: &[&str], version: u64) -> Manifest {
        Manifest {
            drivers: vec![Driver { name: "ZDesigner".into(), environment: "Windows x64".into(), driver_version: version, provider: "ZEBRA".into(), package: Some("z".into()), ..Default::default() }],
            packages: vec![Package { id: "z".into(), targets: targets.iter().map(|s| s.to_string()).collect(), ..Default::default() }],
            ports: vec![
                Port { name: "LAN_1".into(), monitor: "ZDesigner Port Monitor".into(), suggested_host: "192.0.2.67".into(), ..Default::default() },
                Port { name: "TCP".into(), tcp: Some(TcpPort { host: "10.0.0.1".into(), ..Default::default() }), ..Default::default() },
            ],
            ..Default::default()
        }
    }
    fn target(installed: Option<u64>) -> Target {
        Target {
            system: SystemInfo { major: 10, build: 26100, product_type: 3, environment: "Windows x64".into(), ..Default::default() },
            printers: vec![],
            ports: vec![],
            drivers: installed
                .map(|v| RawDriver { driver: Driver { name: "ZDesigner".into(), environment: "Windows x64".into(), driver_version: v, ..Default::default() }, inf_path: String::new(), files: LegacyFiles::default() })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn odd_text_byte_is_ignored() {
        let v = |reg_type, d: &[u8]| DataValue { key: "K".into(), name: "N".into(), reg_type, data: Blob(d.to_vec()) };
        assert!(has_value(&[v(REG_SZ, b"a\0")], &v(REG_SZ, b"a\0\0")));
        assert!(!has_value(&[v(REG_SZ, b"b\0")], &v(REG_SZ, b"a\0\0")));
        assert!(!has_value(&[v(3, b"a\0")], &v(3, b"a\0\0")));
    }

    #[test]
    fn driver_decision() {
        let ok = manifest(&["NTamd64"], 5);
        assert_eq!(driver_state(&ok, "ZDesigner", &target(None)), DriverState::Install);
        assert_eq!(driver_state(&ok, "ZDesigner", &target(Some(5))), DriverState::Same);
        assert_eq!(driver_state(&ok, "ZDesigner", &target(Some(6))), DriverState::Newer);
        assert_eq!(driver_state(&ok, "ZDesigner", &target(Some(4))), DriverState::Install);
        assert_eq!(driver_state(&manifest(&["NTx86"], 5), "ZDesigner", &target(None)), DriverState::Incompatible);
        assert_eq!(driver_state(&ok, "Inny", &target(None)), DriverState::Missing);
    }

    #[test]
    fn port_proposal() {
        let (m, t) = (manifest(&[], 1), target(None));
        let p = |port: &str| Printer { port: port.into(), ..Default::default() };
        assert_eq!(proposed_port(&p("TCP"), &m, &t), ("TCP".into(), true));
        assert_eq!(proposed_port(&p("LAN_1"), &m, &t), ("192.0.2.67".into(), false));
        assert_eq!(proposed_port(&p("nieznany"), &m, &t), (String::new(), false));
    }

    #[test]
    fn info_keeps_only_safe_attributes() {
        let p = Printer { name: "A".into(), attributes: 0xa48 | spooler::ATTR_TS, ..Default::default() };
        let f = Fields { p: &p, port: "x", driver: "d", processor: "winprint", separator: "", share: "", shared: false, extra: 0 };
        assert_eq!(with_info(&f, |i| i.Attributes), 0xa40);
        let f = Fields { share: "S", shared: true, ..f };
        assert_eq!(with_info(&f, |i| i.Attributes), 0xa48);
    }
}
