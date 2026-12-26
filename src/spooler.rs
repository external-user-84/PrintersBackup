//! Bezpieczne opakowanie funkcji bufora wydruku (winspool).
use crate::model::*;
use crate::winutil::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::DEVMODEW;
use windows_sys::Win32::Graphics::Printing::*;

pub const ATTR_SHARED: u32 = 0x8;
pub const ATTR_NETWORK: u32 = 0x10;
pub const ATTR_PUBLISHED: u32 = 0x2000;
pub const ATTR_TS: u32 = 0x8000;
pub const ATTR_PER_USER: u32 = 0x40_0000;
pub const ATTR_CLOUD: u32 = 0x80_0000;
/// Opcje kolejki ustawiane przez administratora; pozostałe bity system nadaje sam.
pub const ATTR_RESTORABLE: u32 = 0x1 | 0x2 | 0x80 | 0x100 | 0x200 | 0x800 | 0x1000;

/// RPC_S_SERVER_UNAVAILABLE: usługa bufora wydruku nie odpowiada.
const RPC_UNAVAILABLE: u32 = 1722;

pub type Buffer = Vec<u64>; // u64, żeby struktury były wyrównane do 8 bajtów

fn fetch(mut call: impl FnMut(*mut u8, u32, *mut u32) -> i32) -> Result<Buffer> {
    let mut need = 0u32;
    let mut buf: Buffer = Vec::new();
    for _ in 0..8 {
        let cb = (buf.len() * 8) as u32;
        let p = if buf.is_empty() { null_mut() } else { buf.as_mut_ptr().cast() };
        if call(p, cb, &mut need) != 0 {
            return Ok(buf);
        }
        let e = unsafe { GetLastError() };
        if e != ERROR_INSUFFICIENT_BUFFER && e != ERROR_MORE_DATA {
            return Err(Error::win(e));
        }
        buf = vec![0; (need as usize).div_ceil(8) + 8];
    }
    Err(Error::win(ERROR_INSUFFICIENT_BUFFER))
}

fn list<T, R>(mut call: impl FnMut(*mut u8, u32, *mut u32, *mut u32) -> i32, map: impl Fn(&T) -> R) -> Result<Vec<R>> {
    let mut n = 0u32;
    let buf = fetch(|p, cb, need| call(p, cb, need, &mut n))?;
    if n == 0 || buf.is_empty() {
        return Ok(Vec::new());
    }
    Ok(unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<T>(), n as usize) }.iter().map(map).collect())
}

// ---------------------------------------------------------------- uchwyt drukarki

pub struct PrinterHandle(pub PRINTER_HANDLE);

impl Drop for PrinterHandle {
    fn drop(&mut self) {
        unsafe { ClosePrinter(self.0) };
    }
}

impl PrinterHandle {
    /// `None` jako nazwa oznacza lokalny serwer wydruku.
    pub fn open(name: Option<&str>, access: u32) -> Result<Self> {
        let w = name.map(wide);
        let d = PRINTER_DEFAULTSW { pDatatype: null_mut(), pDevMode: null_mut(), DesiredAccess: access };
        let mut h: PRINTER_HANDLE = unsafe { std::mem::zeroed() };
        if unsafe { OpenPrinterW(w.as_ref().map_or(null(), |w| w.as_ptr()), &mut h, &d) } == 0 {
            let e = Error::last();
            return Err(if e.code == RPC_UNAVAILABLE { spooler_down() } else { e });
        }
        Ok(PrinterHandle(h))
    }

    pub fn get(&self, level: u32) -> Result<Buffer> {
        fetch(|p, cb, need| unsafe { GetPrinterW(self.0, level, p, cb, need) })
    }

    /// # Safety
    /// `info` musi odpowiadać strukturze PRINTER_INFO_`level`.
    pub unsafe fn set<T>(&self, level: u32, info: &T) -> Result<()> {
        if unsafe { SetPrinterW(self.0, level, (info as *const T).cast(), 0) } == 0 { Err(Error::last()) } else { Ok(()) }
    }

    /// DEVMODE z PRINTER_INFO_8 (dla wszystkich) lub PRINTER_INFO_9 (dla użytkownika).
    pub fn devmode(&self, level: u32) -> Option<Vec<u8>> {
        let buf = self.get(level).ok()?;
        unsafe { copy_devmode(*buf.as_ptr().cast::<*const DEVMODEW>()) }
    }

    pub fn permissions(&self) -> Result<Option<(Vec<Ace>, usize)>> {
        let buf = self.get(3)?;
        Ok(unsafe { crate::security::read_dacl(*buf.as_ptr().cast()) })
    }

    fn keys(&self, parent: &str) -> Vec<String> {
        let k = wide(parent);
        let mut need = 0u32;
        let mut buf = vec![0u16; 512];
        for _ in 0..5 {
            let r = unsafe { EnumPrinterKeyW(self.0, k.as_ptr(), buf.as_mut_ptr(), (buf.len() * 2) as u32, &mut need) };
            match r {
                0 => return unsafe { from_multi_sz(buf.as_ptr()) },
                ERROR_MORE_DATA => buf = vec![0; need as usize / 2 + 64],
                _ => return Vec::new(),
            }
        }
        Vec::new()
    }

    fn values(&self, key: &str) -> Result<Vec<DataValue>> {
        let k = wide(key);
        let (mut need, mut n) = (0u32, 0u32);
        let mut buf: Buffer = vec![0; 512];
        for _ in 0..8 {
            let r = unsafe { EnumPrinterDataExW(self.0, k.as_ptr(), buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut need, &mut n) };
            match r {
                0 => {
                    let v = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_ENUM_VALUESW>(), n as usize) };
                    return Ok(v
                        .iter()
                        .map(|v| DataValue {
                            key: key.to_string(),
                            name: unsafe { from_pwstr(v.pValueName) },
                            reg_type: v.dwType,
                            data: Blob(if v.pData.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(v.pData, v.cbData as usize) }.to_vec() }),
                        })
                        .collect());
                }
                ERROR_MORE_DATA => buf = vec![0; (need as usize).div_ceil(8) + 64],
                ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
                e => return Err(Error::win(e)),
            }
        }
        Err(Error::win(ERROR_MORE_DATA))
    }

    /// Cała konfiguracja sterownika, rekurencyjnie. Pomija klucze, które bufor wydruku
    /// i Plug and Play wypełniają same na każdym komputerze.
    pub fn data(&self) -> Result<Vec<DataValue>> {
        let mut out = Vec::new();
        let mut todo: Vec<String> = self.keys("");
        todo.retain(|k| !["DsSpooler", "DsDriver", "DsUser", "PnPData", "CopyFiles"].iter().any(|s| s.eq_ignore_ascii_case(k)));
        while let Some(k) = todo.pop() {
            out.extend(self.values(&k)?);
            todo.extend(self.keys(&k).into_iter().map(|s| format!("{k}\\{s}")));
        }
        Ok(out)
    }

    pub fn set_data(&self, v: &DataValue) -> Result<()> {
        let (k, n) = (wide(&v.key), wide(&v.name));
        let r = unsafe { SetPrinterDataExW(self.0, k.as_ptr(), n.as_ptr(), v.reg_type, v.data.0.as_ptr(), v.data.0.len() as u32) };
        if r == 0 { Ok(()) } else { Err(Error::win(r)) }
    }

    /// Przepuszcza ustawienia przez sterownik, który dopasowuje je do swojej wersji.
    pub fn merge_devmode(&self, name: &str, input: &[u8]) -> Result<Vec<u8>> {
        let n = wide(name);
        let inp: Buffer = to_aligned(input);
        unsafe {
            let need = DocumentPropertiesW(null_mut(), self.0, n.as_ptr(), null_mut(), null(), 0);
            if need <= 0 {
                return Err(Error::last());
            }
            let mut out: Buffer = vec![0; (need as usize).max(input.len()).div_ceil(8) + 128];
            // DM_IN_BUFFER (8) | DM_OUT_BUFFER (2)
            let r = DocumentPropertiesW(null_mut(), self.0, n.as_ptr(), out.as_mut_ptr().cast(), inp.as_ptr().cast(), 8 | 2);
            if r < 0 {
                return Err(Error::last());
            }
            copy_devmode(out.as_ptr().cast()).ok_or_else(|| Error::win(ERROR_INVALID_DATA))
        }
    }
}

pub fn spooler_down() -> Error {
    Error {
        code: RPC_UNAVAILABLE,
        text: crate::tr!(
            "Usługa „Bufor wydruku” (Spooler) nie działa. Uruchom ją i spróbuj ponownie.",
            "The Print Spooler service is not running. Start it and try again."
        )
        .into(),
    }
}

pub fn to_aligned(b: &[u8]) -> Buffer {
    let mut v: Buffer = vec![0; b.len().div_ceil(8) + 1];
    unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), v.as_mut_ptr().cast(), b.len()) };
    v
}

unsafe fn copy_devmode(p: *const DEVMODEW) -> Option<Vec<u8>> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let n = (*p).dmSize as usize + (*p).dmDriverExtra as usize;
        Some(std::slice::from_raw_parts(p.cast::<u8>(), n).to_vec())
    }
}

/// Porównuje ustawienia bez nazwy drukarki (pierwsze 64 bajty), którą sterowniki zapisują różnie.
pub fn same_settings(a: Option<&[u8]>, b: Option<&[u8]>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.len() == b.len() && a.get(64..) == b.get(64..),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// Rozmiary z nagłówka DEVMODE: (część publiczna, dane sterownika). `None`, gdy bufor jest uszkodzony.
pub fn devmode_sizes(b: &[u8]) -> Option<(usize, usize)> {
    let u = |o: usize| b.get(o..o + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as usize);
    let (size, extra) = (u(68)?, u(70)?);
    (size >= 76 && size + extra <= b.len()).then_some((size, extra))
}

/// Tylko część publiczna (papier, orientacja, dupleks…), zrozumiała dla każdego sterownika.
pub fn public_devmode(b: &[u8]) -> Option<Vec<u8>> {
    let (size, _) = devmode_sizes(b)?;
    let mut v = b[..size].to_vec();
    v[70] = 0;
    v[71] = 0;
    Some(v)
}

// ---------------------------------------------------------------- listy

pub struct RawPrinter {
    pub printer: Printer,
    pub devmode: Option<Vec<u8>>,
}

pub fn printers() -> Result<Vec<RawPrinter>> {
    let default = default_printer();
    list(
        |p, cb, need, n| unsafe { EnumPrintersW(PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS, null(), 2, p, cb, need, n) },
        |i: &PRINTER_INFO_2W| unsafe { raw_printer(i, &default) },
    )
    .map_err(|e| if e.code == RPC_UNAVAILABLE { spooler_down() } else { e })
}

unsafe fn raw_printer(i: &PRINTER_INFO_2W, default: &str) -> RawPrinter {
    unsafe {
        let name = from_pwstr(i.pPrinterName);
        RawPrinter {
            devmode: copy_devmode(i.pDevMode),
            printer: Printer {
                is_default: name == default,
                name,
                driver: from_pwstr(i.pDriverName),
                port: from_pwstr(i.pPortName),
                share_name: from_pwstr(i.pShareName),
                comment: from_pwstr(i.pComment),
                location: from_pwstr(i.pLocation),
                separator_file: from_pwstr(i.pSepFile),
                print_processor: from_pwstr(i.pPrintProcessor),
                datatype: from_pwstr(i.pDatatype),
                parameters: from_pwstr(i.pParameters),
                attributes: i.Attributes,
                priority: i.Priority,
                default_priority: i.DefaultPriority,
                start_time: i.StartTime,
                until_time: i.UntilTime,
                ..Default::default()
            },
        }
    }
}

pub fn read_printer(h: &PrinterHandle) -> Result<RawPrinter> {
    let buf = h.get(2)?;
    Ok(unsafe { raw_printer(&*buf.as_ptr().cast(), "") })
}

pub fn default_printer() -> String {
    let mut n = 0u32;
    unsafe { GetDefaultPrinterW(null_mut(), &mut n) };
    let mut buf = vec![0u16; n as usize + 1];
    n = buf.len() as u32;
    if unsafe { GetDefaultPrinterW(buf.as_mut_ptr(), &mut n) } == 0 { String::new() } else { from_buf(&buf) }
}

pub struct RawDriver {
    pub driver: Driver,
    pub inf_path: String,
    pub files: LegacyFiles,
}

pub fn drivers() -> Result<Vec<RawDriver>> {
    let all = wide("all");
    list(
        |p, cb, need, n| unsafe { EnumPrinterDriversW(null(), all.as_ptr(), 8, p, cb, need, n) },
        |d: &DRIVER_INFO_8W| unsafe {
            RawDriver {
                driver: Driver {
                    name: from_pwstr(d.pName),
                    environment: from_pwstr(d.pEnvironment),
                    version: d.cVersion,
                    driver_version: d.dwlDriverVersion,
                    provider: from_pwstr(d.pszProvider),
                    manufacturer: from_pwstr(d.pszMfgName),
                    print_processor: from_pwstr(d.pszPrintProcessor),
                    monitor: from_pwstr(d.pMonitorName),
                    default_datatype: from_pwstr(d.pDefaultDataType),
                    package: None,
                    legacy: None,
                },
                inf_path: from_pwstr(d.pszInfPath),
                files: LegacyFiles {
                    driver_path: from_pwstr(d.pDriverPath),
                    data_file: from_pwstr(d.pDataFile),
                    config_file: from_pwstr(d.pConfigFile),
                    help_file: from_pwstr(d.pHelpFile),
                    dependent: from_multi_sz(d.pDependentFiles),
                },
            }
        },
    )
}

/// Porty: (nazwa, monitor, opis).
pub fn ports() -> Result<Vec<(String, String, String)>> {
    list(
        |p, cb, need, n| unsafe { EnumPortsW(null(), 2, p, cb, need, n) },
        |i: &PORT_INFO_2W| unsafe { (from_pwstr(i.pPortName), from_pwstr(i.pMonitorName), from_pwstr(i.pDescription)) },
    )
}

/// Formularze (rozmiary papieru) zdefiniowane przez administratora, bez wbudowanych.
pub fn user_forms() -> Result<Vec<Form>> {
    let h = PrinterHandle::open(None, SERVER_ACCESS_ENUMERATE)?;
    let v = list(
        |p, cb, need, n| unsafe { EnumFormsW(h.0, 1, p, cb, need, n) },
        |f: &FORM_INFO_1W| {
            let a = &f.ImageableArea;
            let form = Form { name: unsafe { from_pwstr(f.pName) }, size: [f.Size.cx, f.Size.cy], area: [a.left, a.top, a.right, a.bottom] };
            (f.Flags, form)
        },
    )?;
    Ok(v.into_iter().filter(|(flags, _)| *flags == FORM_USER).map(|(_, f)| f).collect())
}

pub fn driver_directory(env: &str) -> Result<String> {
    let e = wide(env);
    let buf = fetch(|p, cb, need| unsafe { GetPrinterDriverDirectoryW(null(), e.as_ptr(), 1, p, cb, need) })?;
    Ok(unsafe { from_pwstr(buf.as_ptr().cast()) })
}

/// Monitory portów: (nazwa, środowisko, biblioteka).
pub fn monitors() -> Result<Vec<(String, String, String)>> {
    list(
        |p, cb, need, n| unsafe { EnumMonitorsW(null(), 2, p, cb, need, n) },
        |i: &MONITOR_INFO_2W| unsafe { (from_pwstr(i.pName), from_pwstr(i.pEnvironment), from_pwstr(i.pDLLName)) },
    )
}

pub fn print_processors(env: &str) -> Result<Vec<String>> {
    let e = wide(env);
    list(
        |p, cb, need, n| unsafe { EnumPrintProcessorsW(null(), e.as_ptr(), 1, p, cb, need, n) },
        |i: &PRINTPROCESSOR_INFO_1W| unsafe { from_pwstr(i.pName) },
    )
}
