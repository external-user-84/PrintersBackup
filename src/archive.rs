//! Plik kopii: zwykły ZIP z `manifest.json` i pakietami sterowników w `drivers/<id>/`.
use crate::compat;
use crate::model::*;
use crate::winutil::{Error, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MANIFEST: &str = "manifest.json";
const MAX_MANIFEST: u64 = 256 << 20;

fn zip_err(e: zip::result::ZipError) -> Error {
    Error::msg(e.to_string())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Kopiuje strumień i zwraca (rozmiar, SHA-256).
fn copy_hashed(src: &mut impl Read, dst: &mut impl Write) -> std::io::Result<(u64, String)> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok((total, hex(&h.finalize())));
        }
        h.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        total += n as u64;
    }
}

/// Zapis do pliku tymczasowego; dopiero `finish` podmienia plik docelowy.
pub struct Writer {
    zip: Option<ZipWriter<BufWriter<File>>>,
    part: PathBuf,
    target: PathBuf,
    done: bool,
}

impl Writer {
    pub fn create(target: &Path) -> Result<Self> {
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(".part");
        let part = target.with_file_name(name);
        let f = File::create(&part).map_err(|e| Error::from(e).context(part.display()))?;
        Ok(Writer { zip: Some(ZipWriter::new(BufWriter::new(f))), part, target: target.into(), done: false })
    }

    fn options() -> SimpleFileOptions {
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
    }

    fn add_file(&mut self, src: &Path, id: &str, rel: &str) -> Result<FileEntry> {
        let zip = self.zip.as_mut().expect("writer open");
        let mut f = File::open(src).map_err(|e| Error::from(e).context(src.display()))?;
        zip.start_file(format!("drivers/{id}/{rel}"), Self::options()).map_err(zip_err)?;
        let (size, sha256) = copy_hashed(&mut f, zip).map_err(|e| Error::from(e).context(src.display()))?;
        Ok(FileEntry { path: rel.into(), size, sha256 })
    }

    /// Dodaje cały katalog pakietu z magazynu sterowników (bez plików .pnf, które Windows tworzy sam).
    pub fn add_package(&mut self, inf: &Path, id: &str) -> Result<Package> {
        let root = inf.parent().unwrap_or(Path::new(""));
        let mut files = Vec::new();
        collect(root, "", &mut files)?;
        let mut p = Package {
            id: id.into(),
            inf: inf.file_name().unwrap_or_default().to_string_lossy().into(),
            targets: compat::inf_targets(&compat::decode_text(&fs::read(inf)?)),
            files: Vec::new(),
        };
        for (path, rel) in files {
            p.files.push(self.add_file(&path, id, &rel)?);
        }
        Ok(p)
    }

    /// Stary sterownik bez pakietu: pojedyncze pliki z katalogu bufora wydruku.
    pub fn add_legacy(&mut self, paths: &[String], id: &str) -> Result<Package> {
        let mut p = Package { id: id.into(), ..Default::default() };
        for s in paths.iter().filter(|s| !s.is_empty()) {
            let rel = base_name(s);
            if !p.files.iter().any(|f| f.path.eq_ignore_ascii_case(&rel)) {
                p.files.push(self.add_file(Path::new(s), id, &rel)?);
            }
        }
        Ok(p)
    }

    pub fn finish(mut self, m: &Manifest) -> Result<()> {
        let mut zip = self.zip.take().expect("writer open");
        zip.start_file(MANIFEST, Self::options()).map_err(zip_err)?;
        serde_json::to_writer_pretty(&mut zip, m).map_err(|e| Error::msg(e.to_string()))?;
        let f = zip.finish().map_err(zip_err)?.into_inner().map_err(|e| Error::msg(e.to_string()))?;
        f.sync_all()?;
        drop(f);
        // Najpierw sprawdzenie, potem podmiana: istniejąca dobra kopia nie zginie.
        Reader::open(&self.part)?.verify(&mut |_, _| {})?;
        fs::rename(&self.part, &self.target)?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if !self.done {
            self.zip = None;
            let _ = fs::remove_file(&self.part);
        }
    }
}

pub fn base_name(p: &str) -> String {
    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
}

fn collect(dir: &Path, rel: &str, out: &mut Vec<(PathBuf, String)>) -> Result<()> {
    for e in fs::read_dir(dir).map_err(|e| Error::from(e).context(dir.display()))? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        let t = e.file_type()?;
        if t.is_dir() {
            collect(&e.path(), &r, out)?;
        } else if t.is_file() && !name.to_ascii_lowercase().ends_with(".pnf") {
            out.push((e.path(), r));
        }
    }
    Ok(())
}

pub struct Reader {
    zip: ZipArchive<BufReader<File>>,
    pub manifest: Manifest,
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let bad = || Error::msg(crate::tr!("To nie jest plik kopii PrintersBackup albo jest uszkodzony.", "This is not a PrintersBackup file, or it is damaged."));
        let f = File::open(path).map_err(|e| Error::from(e).context(path.display()))?;
        let mut zip = ZipArchive::new(BufReader::new(f)).map_err(|_| bad())?;
        let manifest: Manifest = {
            let e = zip.by_name(MANIFEST).map_err(|_| bad())?;
            if e.size() > MAX_MANIFEST {
                return Err(bad());
            }
            let mut text = String::new();
            e.take(MAX_MANIFEST).read_to_string(&mut text).map_err(|_| bad())?;
            serde_json::from_str(&text).map_err(|e| Error::msg(format!("{} ({e})", bad().text)))?
        };
        if manifest.format != FORMAT_ID {
            return Err(bad());
        }
        if manifest.format_version > FORMAT_VERSION {
            return Err(Error::msg(crate::tr!(
                "Kopia pochodzi z nowszej wersji programu. Użyj najnowszego PrintersBackup.",
                "This backup was made by a newer version. Use the latest PrintersBackup."
            )));
        }
        Ok(Reader { zip, manifest })
    }

    /// Sprawdza sumy kontrolne wszystkich plików.
    pub fn verify(&mut self, progress: &mut dyn FnMut(usize, usize)) -> Result<()> {
        let packages = self.manifest.packages.clone();
        let total = packages.iter().map(|p| p.files.len()).sum();
        let mut n = 0;
        for p in &packages {
            for f in &p.files {
                self.copy_entry(p, f, &mut std::io::sink())?;
                n += 1;
                progress(n, total);
            }
        }
        Ok(())
    }

    fn copy_entry(&mut self, p: &Package, f: &FileEntry, dst: &mut impl Write) -> Result<()> {
        let name = format!("drivers/{}/{}", p.id, f.path);
        let e = self.zip.by_name(&name).map_err(|e| zip_err(e).context(&name))?;
        // take(): plik większy niż w spisie nie zapełni dysku.
        let (size, sha) = copy_hashed(&mut e.take(f.size + 1), dst).map_err(|e| Error::from(e).context(&name))?;
        if size != f.size || sha != f.sha256 {
            return Err(Error::msg(crate::trf!("Uszkodzony plik w kopii: {name}", "Damaged file in the backup: {name}")));
        }
        Ok(())
    }

    /// Wypakowuje pakiet do `dest` i zwraca ten katalog.
    pub fn extract(&mut self, id: &str, dest: &Path) -> Result<Package> {
        let p = self
            .manifest
            .packages
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| Error::msg(crate::trf!("Brak pakietu {id} w kopii", "Package {id} is missing from the backup")))?;
        for f in &p.files {
            let out = dest.join(safe_relative(&f.path)?);
            if let Some(d) = out.parent() {
                fs::create_dir_all(d)?;
            }
            let mut w = File::create(&out).map_err(|e| Error::from(e).context(out.display()))?;
            self.copy_entry(&p, f, &mut w)?;
        }
        Ok(p)
    }
}

/// Odrzuca ścieżki wychodzące poza katalog pakietu (spreparowane archiwum).
pub fn safe_relative(p: &str) -> Result<PathBuf> {
    let path = PathBuf::from(p.replace('/', "\\"));
    let ok = !p.is_empty() && !p.contains(':') && path.components().all(|c| matches!(c, Component::Normal(_)));
    if ok { Ok(path) } else { Err(Error::msg(crate::trf!("Niedozwolona ścieżka w kopii: {p}", "Illegal path in the backup: {p}"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("pkg/sub")).unwrap();
        d
    }

    #[test]
    fn unsafe_paths_are_rejected() {
        for p in ["../x", "a/../../x", "C:\\x", "\\\\srv\\x", "/x", "", "a:b", "..\\x"] {
            assert!(safe_relative(p).is_err(), "{p}");
        }
        assert_eq!(safe_relative("a/b.dll").unwrap(), PathBuf::from("a\\b.dll"));
    }

    #[test]
    fn roundtrip_and_damage_detection() {
        let d = temp("zip");
        fs::write(d.join("pkg/x.inf"), "[Manufacturer]\na=b,NTamd64\n").unwrap();
        fs::write(d.join("pkg/x.PNF"), "cache").unwrap();
        fs::write(d.join("pkg/sub/y.dll"), vec![7u8; 100_000]).unwrap();
        let file = d.join("a.pbak");
        let mut w = Writer::create(&file).unwrap();
        let p = w.add_package(&d.join("pkg/x.inf"), "x").unwrap();
        assert_eq!((p.files.len(), p.targets.as_slice()), (2, &["NTamd64".to_string()][..]));
        let mut m = Manifest { format: FORMAT_ID.into(), format_version: 1, packages: vec![p], ..Default::default() };
        w.finish(&m).unwrap();
        assert!(!d.join("a.pbak.part").exists());

        let out = d.join("out");
        Reader::open(&file).unwrap().extract("x", &out).unwrap();
        assert_eq!(fs::read(out.join("sub/y.dll")).unwrap(), vec![7u8; 100_000]);

        // Zła suma kontrolna: zapis ma się nie udać i nie ruszyć poprzedniej kopii.
        let before = fs::read(&file).unwrap();
        let mut w = Writer::create(&file).unwrap();
        m.packages = vec![w.add_package(&d.join("pkg/x.inf"), "x").unwrap()];
        m.packages[0].files[0].sha256 = "00".into();
        assert!(w.finish(&m).is_err());
        assert_eq!(fs::read(&file).unwrap(), before);
        assert!(!d.join("a.pbak.part").exists());
        fs::write(d.join("bad.pbak"), "nie zip").unwrap();
        assert!(Reader::open(&d.join("bad.pbak")).is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}
