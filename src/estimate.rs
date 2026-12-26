//! Szacowanie rozmiaru pliku kopii przed jej utworzeniem.
use crate::spooler;
use crate::winutil::*;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use zip::write::SimpleFileOptions;

/// Ustawienia, uprawnienia i konfiguracja jednej drukarki po kompresji, z zapasem.
const PER_PRINTER: u64 = 60 << 10;
const CHUNK: usize = 256 << 10;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Size {
    /// Przewidywany rozmiar po kompresji.
    pub packed: u64,
    /// Rozmiar bez kompresji: tyle najwyżej może mieć plik.
    pub raw: u64,
}

/// Rozmiary pakietów oraz pakiety używane przez sterowniki o danej nazwie (wszystkie architektury).
#[derive(Default, Debug)]
pub struct Sizes {
    packages: BTreeMap<String, Size>,
    drivers: BTreeMap<String, Vec<String>>,
}

impl Sizes {
    /// Mierzy pakiety sterowników, których używają drukarki.
    pub fn measure(used: &[String]) -> Result<Self> {
        let mut s = Sizes::default();
        #[cfg(feature = "demo")]
        if true {
            for n in used {
                s.packages.insert(n.clone(), crate::demo::size_of_package(n));
                s.drivers.insert(n.clone(), vec![n.clone()]);
            }
            return Ok(s);
        }
        for d in spooler::drivers()? {
            if !used.contains(&d.driver.name) {
                continue;
            }
            let key = if d.inf_path.is_empty() { format!("{}|{}", d.driver.name, d.driver.environment) } else { d.inf_path.to_lowercase() };
            if !s.packages.contains_key(&key) {
                let mut files = Vec::new();
                match Path::new(&d.inf_path).parent().filter(|_| !d.inf_path.is_empty()) {
                    Some(dir) => list(dir, &mut files),
                    None => {
                        let f = &d.files;
                        let single = [&f.driver_path, &f.data_file, &f.config_file, &f.help_file];
                        files.extend(single.into_iter().chain(&f.dependent).filter_map(|p| Some((PathBuf::from(p), fs::metadata(p).ok()?.len()))));
                    }
                }
                s.packages.insert(key.clone(), package_size(files));
            }
            s.drivers.entry(d.driver.name).or_default().push(key);
        }
        Ok(s)
    }

    /// Pakiet wspólny dla wielu drukarek liczy się raz, tak jak w pliku kopii.
    pub fn total<'a>(&self, drivers: impl Iterator<Item = &'a str>, include_drivers: bool) -> Size {
        let (mut n, mut keys) = (0, std::collections::BTreeSet::new());
        for d in drivers {
            n += 1;
            if include_drivers {
                keys.extend(self.drivers.get(d).into_iter().flatten());
            }
        }
        let mut t = Size { packed: n * PER_PRINTER, raw: n * PER_PRINTER };
        for s in keys.into_iter().filter_map(|k| self.packages.get(k)) {
            t.packed += s.packed;
            t.raw += s.raw;
        }
        t
    }
}

fn list(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            list(&e.path(), out);
        } else if !e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".pnf") {
            out.push((e.path(), m.len()));
        }
    }
}

/// Największe pliki decydują o wyniku, więc z nich bierze próbki; resztę liczy ich średnią.
fn package_size(mut files: Vec<(PathBuf, u64)>) -> Size {
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let raw: u64 = files.iter().map(|f| f.1).sum();
    let (mut seen, mut packed) = (0u64, 0f64);
    for (p, len) in files.iter().take(48) {
        if let Some(r) = sample_ratio(p, *len) {
            seen += len;
            packed += *len as f64 * r;
        }
    }
    let average = if seen > 0 { packed / seen as f64 } else { 0.5 };
    Size { packed: (packed + (raw - seen) as f64 * average) as u64 + files.len() as u64 * 300, raw }
}

fn sample_ratio(p: &Path, len: u64) -> Option<f64> {
    let mut f = File::open(p).ok()?;
    let mut data = Vec::new();
    // Cztery fragmenty rozłożone po pliku; małe pliki w całości.
    let parts = if len <= 4 * CHUNK as u64 { 1 } else { 4 };
    for i in 0..parts {
        f.seek(SeekFrom::Start(if parts == 1 { 0 } else { (len - CHUNK as u64) / 3 * i })).ok()?;
        (&mut f).take(if parts == 1 { len } else { CHUNK as u64 }).read_to_end(&mut data).ok()?;
    }
    if data.is_empty() {
        return None;
    }
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file("x", SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).ok()?;
    z.write_all(&data).ok()?;
    Some((z.finish().ok()?.into_inner().len() as f64 / data.len() as f64).min(1.0))
}

/// Wolne miejsce dostępne dla użytkownika w podanym folderze.
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut w = wide(&dir.to_string_lossy());
    if w.len() > 1 && w[w.len() - 2] != b'\\' as u16 {
        w.insert(w.len() - 1, b'\\' as u16); // wymagane przy ścieżkach sieciowych
    }
    let mut free = 0u64;
    (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(free)
}

/// `47 MB`, `1,3 GB`; mniejsze niż 1 MB zaokrągla do 1 MB.
pub fn show(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb >= 1024.0 {
        let s = format!("{:.1} GB", mb / 1024.0);
        if crate::i18n::lang() == crate::i18n::Lang::Pl { s.replace('.', ",") } else { s }
    } else {
        format!("{:.0} MB", mb.ceil().max(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_package_counts_once() {
        let size = Size { packed: 10 << 20, raw: 40 << 20 };
        let s = Sizes { packages: [("z".to_string(), size)].into(), drivers: [("A".to_string(), vec!["z".to_string()]), ("B".to_string(), vec!["z".to_string()])].into() };
        let t = s.total(["A", "B", "A"].into_iter(), true);
        assert_eq!(t, Size { packed: size.packed + 3 * PER_PRINTER, raw: size.raw + 3 * PER_PRINTER });
        assert_eq!(s.total(["A"].into_iter(), false).raw, PER_PRINTER);
    }

    #[test]
    fn free_space_of_system_folder() {
        assert!(free_space(Path::new("C:\\Windows")).unwrap() > 0);
        assert_eq!(free_space(Path::new("C:\\nie-ma-takiego-folderu")), None);
    }
}
