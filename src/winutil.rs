//! Drobne pomocniki Win32: teksty, błędy, rejestr, informacje o systemie, podniesienie uprawnień.
use crate::model::SystemInfo;
use std::fmt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Diagnostics::Debug::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

#[derive(Debug, Clone)]
pub struct Error {
    pub code: u32,
    pub text: String,
}
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for Error {}

impl Error {
    pub fn msg(text: impl Into<String>) -> Self {
        Error { code: 0, text: text.into() }
    }
    pub fn win(code: u32) -> Self {
        Error { code, text: format!("{} ({})", describe(code), show_code(code)) }
    }
    pub fn last() -> Self {
        Self::win(unsafe { GetLastError() })
    }
    pub fn context(self, what: impl fmt::Display) -> Self {
        Error { code: self.code, text: format!("{what}: {}", self.text) }
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error { code: e.raw_os_error().unwrap_or(0) as u32, text: e.to_string() }
    }
}

fn show_code(code: u32) -> String {
    if code > 0xffff { format!("0x{code:08X}") } else { code.to_string() }
}

fn describe(code: u32) -> String {
    let mut buf = [0u16; 1024];
    let n = unsafe {
        FormatMessageW(
            FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
            null(),
            code,
            0,
            buf.as_mut_ptr(),
            buf.len() as u32,
            null(),
        )
    };
    let s = String::from_utf16_lossy(&buf[..n as usize]).trim().trim_end_matches('.').to_string();
    if s.is_empty() { crate::tr!("Błąd systemu Windows", "Windows error").to_string() } else { s }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// # Safety
/// `p` musi być NULL albo wskazywać tekst UTF-16 zakończony zerem.
pub unsafe fn from_pwstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// # Safety
/// `p` musi być NULL albo wskazywać listę MULTI_SZ.
pub unsafe fn from_multi_sz(mut p: *const u16) -> Vec<String> {
    let mut out = Vec::new();
    if p.is_null() {
        return out;
    }
    unsafe {
        while *p != 0 {
            let s = from_pwstr(p);
            p = p.add(s.encode_utf16().count() + 1);
            out.push(s);
        }
    }
    out
}

pub fn from_buf(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

// ---------------------------------------------------------------- rejestr (HKLM, tylko odczyt)

pub fn reg_string(path: &str, name: &str) -> Option<String> {
    let (p, n) = (wide(path), wide(name));
    let mut cb = 0u32;
    unsafe {
        if RegGetValueW(HKEY_LOCAL_MACHINE, p.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut cb) != 0 {
            return None;
        }
        let mut buf = vec![0u16; cb as usize / 2 + 1];
        cb = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_LOCAL_MACHINE, p.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut cb) != 0 {
            return None;
        }
        Some(from_buf(&buf))
    }
}

pub fn reg_dword(path: &str, name: &str) -> Option<u32> {
    let (p, n) = (wide(path), wide(name));
    let (mut v, mut cb) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, p.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&raw mut v).cast(), &mut cb)
    };
    (r == 0).then_some(v)
}

// ---------------------------------------------------------------- system

pub fn system_info() -> SystemInfo {
    #[cfg(feature = "demo")]
    if true {
        return crate::demo::system_info();
    }
    const CV: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = reg_string(CV, "CurrentBuildNumber").and_then(|s| s.parse().ok()).unwrap_or(0);
    let product_type = match reg_string(r"SYSTEM\CurrentControlSet\Control\ProductOptions", "ProductType").as_deref() {
        Some("LanmanNT") => 2,
        Some("ServerNT") => 3,
        _ => 1,
    };
    let mut os_name = reg_string(CV, "ProductName").unwrap_or_else(|| "Windows".into());
    if product_type == 1 && build >= 22000 {
        // Windows 11 nadal wpisuje w rejestrze „Windows 10".
        os_name = os_name.replace("Windows 10", "Windows 11");
    }
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    SystemInfo {
        machine_sid: crate::security::account_sid(&computer).unwrap_or_default(),
        computer,
        os_name,
        major: reg_dword(CV, "CurrentMajorVersionNumber").unwrap_or(10),
        minor: reg_dword(CV, "CurrentMinorVersionNumber").unwrap_or(0),
        build,
        product_type,
        environment: native_environment().to_string(),
    }
}

/// Środowisko druku systemu (a nie tego procesu, który na ARM64 może być emulowany).
pub fn native_environment() -> &'static str {
    match reg_string(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment", "PROCESSOR_ARCHITECTURE").as_deref() {
        Some("ARM64") => "Windows ARM64",
        _ => "Windows x64",
    }
}

pub fn process_environment() -> &'static str {
    if cfg!(target_arch = "aarch64") { "Windows ARM64" } else { "Windows x64" }
}

pub fn is_elevated() -> bool {
    if cfg!(feature = "demo") {
        return true;
    }
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut n = 0;
        let ok = GetTokenInformation(token, TokenElevation, (&raw mut e).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        CloseHandle(token);
        ok != 0 && e.TokenIsElevated != 0
    }
}

pub fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut buf = [0u64; 32];
        let mut n = 0;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut n);
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        crate::security::sid_to_string((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

/// Nazwy podkluczy HKLM; pusta lista, gdy klucza nie ma.
pub fn reg_subkeys(path: &str) -> Vec<String> {
    subkeys_in(HKEY_LOCAL_MACHINE, path)
}

/// Wartości klucza HKLM jako (nazwa, typ, dane).
pub fn reg_values(path: &str) -> Vec<(String, u32, Vec<u8>)> {
    values_in(HKEY_LOCAL_MACHINE, path)
}

fn subkeys_in(root: HKEY, path: &str) -> Vec<String> {
    let mut out = Vec::new();
    with_key(root, path, |k| {
        for i in 0.. {
            let mut b = [0u16; 256];
            let mut n = b.len() as u32;
            if unsafe { RegEnumKeyExW(k, i, b.as_mut_ptr(), &mut n, null(), null_mut(), null_mut(), null_mut()) } != 0 {
                break;
            }
            out.push(from_buf(&b));
        }
    });
    out
}

fn values_in(root: HKEY, path: &str) -> Vec<(String, u32, Vec<u8>)> {
    let mut out = Vec::new();
    with_key(root, path, |k| {
        for i in 0.. {
            let mut name = vec![0u16; 16384];
            let mut data = vec![0u8; 256 << 10];
            let (mut n, mut cb, mut kind) = (name.len() as u32, data.len() as u32, 0);
            match unsafe { RegEnumValueW(k, i, name.as_mut_ptr(), &mut n, null(), &mut kind, data.as_mut_ptr(), &mut cb) } {
                0 => {
                    data.truncate(cb as usize);
                    out.push((from_buf(&name), kind, data));
                }
                ERROR_MORE_DATA => out.push((from_buf(&name), kind, Vec::new())),
                _ => break,
            }
        }
    });
    out
}

fn with_key(root: HKEY, path: &str, f: impl FnOnce(HKEY)) -> bool {
    let p = wide(path);
    let mut k: HKEY = null_mut();
    let ok = unsafe { RegOpenKeyExW(root, p.as_ptr(), 0, KEY_READ, &mut k) } == 0;
    if ok {
        f(k);
        unsafe { RegCloseKey(k) };
    }
    ok
}

pub fn reg_text(d: &[u8]) -> String {
    from_buf(&d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
}

// ---------------------------------------------------------------- ustawienia wydruku kont (HKEY_USERS)

const PER_USER: &str = r"Printers\DevModePerUser";

/// SID-y kont, których rejestr jest teraz załadowany (zalogowani użytkownicy i działające usługi).
pub fn loaded_accounts() -> Vec<String> {
    let mut v = subkeys_in(HKEY_USERS, "");
    v.retain(|s| s.starts_with("S-1-5-") && !s.ends_with("_Classes"));
    v
}

pub fn account_loaded(sid: &str) -> bool {
    with_key(HKEY_USERS, sid, |_| {})
}

/// Własne ustawienia konta: (drukarka, DEVMODE). Tak samo zapisuje je bufor wydruku.
pub fn account_devmodes(sid: &str) -> Vec<(String, Vec<u8>)> {
    values_in(HKEY_USERS, &format!("{sid}\\{PER_USER}")).into_iter().filter(|v| !v.2.is_empty()).map(|(n, _, d)| (n, d)).collect()
}

pub fn set_account_devmode(sid: &str, printer: &str, devmode: &[u8]) -> Result<()> {
    let (k, n) = (wide(&format!("{sid}\\{PER_USER}")), wide(printer));
    let r = unsafe { RegSetKeyValueW(HKEY_USERS, k.as_ptr(), n.as_ptr(), REG_BINARY, devmode.as_ptr().cast(), devmode.len() as u32) };
    if r == 0 { Ok(()) } else { Err(Error::win(r)) }
}

/// Lokalna data i czas jako `RRRR-MM-DD GG:MM:SS`.
pub fn now() -> String {
    let mut t: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
