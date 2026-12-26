//! Zawartość pliku `manifest.json` w kopii zapasowej.
use base64::Engine as _;
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;
pub const FORMAT_ID: &str = "PrintersBackup";
pub const FILE_EXT: &str = "pbak";

/// Dane binarne zapisywane w JSON jako base64.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blob(pub Vec<u8>);

impl Serialize for Blob {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(&self.0))
    }
}
impl<'de> Deserialize<'de> for Blob {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD
            .decode(s)
            .map(Blob)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub app_version: String,
    /// Czas utworzenia (lokalny), `RRRR-MM-DD GG:MM:SS`.
    pub created: String,
    pub source: SystemInfo,
    pub printers: Vec<Printer>,
    pub ports: Vec<Port>,
    pub drivers: Vec<Driver>,
    pub packages: Vec<Package>,
    pub forms: Vec<Form>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SystemInfo {
    pub computer: String,
    pub os_name: String,
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    /// 1 = stacja robocza, 2 = kontroler domeny, 3 = serwer.
    pub product_type: u32,
    /// Środowisko druku, np. `Windows x64`.
    pub environment: String,
    /// SID komputera; po nim rozpoznajemy konta lokalne w uprawnieniach.
    pub machine_sid: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Normal,
    /// Drukarka dostarczana z systemem lub programem (Print to PDF, OneNote, faks).
    System,
    /// Połączenie z drukarką na innym serwerze (`\\serwer\drukarka`).
    Connection,
    /// Nie do przeniesienia: przekierowana z sesji RDP, ze Sklepu lub z chmury.
    Unsupported,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Printer {
    pub name: String,
    pub kind: Kind,
    pub is_default: bool,
    pub driver: String,
    pub port: String,
    pub share_name: String,
    pub comment: String,
    pub location: String,
    pub separator_file: String,
    pub print_processor: String,
    pub datatype: String,
    pub parameters: String,
    pub attributes: u32,
    pub priority: u32,
    pub default_priority: u32,
    pub start_time: u32,
    pub until_time: u32,
    /// Ustawienia domyślne wydruku dla wszystkich użytkowników (DEVMODE).
    pub devmode: Option<Blob>,
    /// Preferencje użytkownika tworzącego kopię, jeżeli różnią się od domyślnych.
    pub user_devmode: Option<Blob>,
    /// Własne ustawienia innych kont zalogowanych podczas kopii, w tym kont usług.
    #[serde(default)]
    pub account_devmodes: Vec<AccountDevmode>,
    pub permissions: Option<Vec<Ace>>,
    pub data: Vec<DataValue>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountDevmode {
    pub sid: String,
    pub account: String,
    pub devmode: Blob,
}

/// Wartość konfiguracyjna sterownika (PrinterDataEx).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DataValue {
    pub key: String,
    pub name: String,
    #[serde(rename = "type")]
    pub reg_type: u32,
    pub data: Blob,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ace {
    pub allow: bool,
    pub flags: u8,
    pub mask: u32,
    pub sid: String,
    /// Nazwa konta, pomocniczo oraz do odnalezienia kont lokalnych.
    pub account: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub monitor: String,
    pub description: String,
    pub tcp: Option<TcpPort>,
    /// Adres drukarki odczytany z portu WSD lub portu producenta; podpowiedź przy przywracaniu.
    #[serde(default)]
    pub suggested_host: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TcpPort {
    pub host: String,
    /// 1 = RAW, 2 = LPR.
    pub protocol: u32,
    pub port_number: u32,
    pub queue: String,
    pub double_spool: bool,
    pub snmp_enabled: bool,
    pub snmp_community: String,
    pub snmp_index: u32,
    pub mib_index: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Driver {
    pub name: String,
    pub environment: String,
    /// Typ sterownika: 3 albo 4.
    pub version: u32,
    /// Wersja pliku sterownika (cztery człony po 16 bitów).
    pub driver_version: u64,
    pub provider: String,
    pub manufacturer: String,
    pub print_processor: String,
    pub monitor: String,
    pub default_datatype: String,
    /// Identyfikator w `Manifest::packages`; brak = nie udało się dołączyć plików.
    pub package: Option<String>,
    /// Pliki sterownika bez pakietu INF (stare sterowniki); nazwy w katalogu pakietu.
    pub legacy: Option<LegacyFiles>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LegacyFiles {
    pub driver_path: String,
    pub data_file: String,
    pub config_file: String,
    pub help_file: String,
    pub dependent: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Package {
    pub id: String,
    /// Nazwa pliku INF; pusta dla starych sterowników bez pakietu.
    pub inf: String,
    /// Dopiski z sekcji [Manufacturer], np. `NTamd64.10.0`.
    pub targets: Vec<String>,
    pub files: Vec<FileEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileEntry {
    /// Ścieżka względna w pakiecie, rozdzielana znakiem `/`.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Własny rozmiar papieru/etykiety zdefiniowany na serwerze wydruku (w 1/1000 mm).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Form {
    pub name: String,
    pub size: [i32; 2],
    pub area: [i32; 4],
}

pub fn format_driver_version(v: u64) -> String {
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
}
