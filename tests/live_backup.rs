//! Test na prawdziwym buforze wydruku tego komputera. Tylko odczyt: niczego w systemie nie zmienia.
//! Uruchomienie: `cargo test --test live_backup -- --ignored --nocapture`
use printers_backup::{archive::Reader, backup::*, compat, model::*, winutil};

struct Print;
impl Sink for Print {
    fn log(&self, l: Level, t: String) {
        println!("{l:?}: {t}");
    }
    fn progress(&self, _: usize, _: usize) {}
}

#[test]
#[ignore]
fn backup_of_this_computer() {
    printers_backup::i18n::detect();
    let (printers, ports) = scan().unwrap();
    for p in &printers {
        let monitor = ports.iter().find(|x| x.name == p.port).map_or("?", |x| x.monitor.as_str());
        println!("{:?} | {} | {} | {} | {monitor} | default={}", p.kind, p.name, p.driver, p.port, p.is_default);
    }
    let names: Vec<String> = printers.iter().filter(|p| p.kind != Kind::Unsupported).map(|p| p.name.clone()).collect();
    let file = std::env::temp_dir().join("PrintersBackup-live-test.pbak");
    let s = create(&names, &file, true, &Print).unwrap();
    println!("{s:?}");
    assert_eq!(s.saved, names.len());
    let r = Reader::open(&file).unwrap();
    let os = winutil::system_info();
    println!("{} | {} | {}.{}.{} typ {} | {}", os.computer.len(), os.os_name, os.major, os.minor, os.build, os.product_type, os.environment);
    for p in &r.manifest.printers {
        println!("{}: devmode {:?} user {:?} ace {:?} dane {} klucze {:?}", p.name, p.devmode.as_ref().map(|b| b.0.len()), p.user_devmode.as_ref().map(|b| b.0.len()), p.permissions.as_ref().map(|a| a.len()), p.data.len(), p.data.iter().map(|d| d.key.as_str()).collect::<std::collections::BTreeSet<_>>());
    }
    for p in &r.manifest.packages {
        println!("{}: {} plików, {:?}, zgodny: {}", p.id, p.files.len(), p.targets, compat::supports(&p.targets, &os));
    }
    println!("formularze: {:?}", r.manifest.forms);
    std::fs::remove_file(&file).unwrap();
}

#[test]
#[ignore]
fn diagnostics_of_this_computer() {
    printers_backup::i18n::detect();
    let (text, errors) = printers_backup::diag::build(&Print);
    println!("{text}\nBŁĘDY: {errors}");
    let community = ports_with_custom_community();
    assert!(community.iter().all(|c| !text.contains(c.as_str())), "nazwa community SNMP nie może trafić do raportu");
}

fn ports_with_custom_community() -> Vec<String> {
    let all = printers_backup::ports::all().unwrap();
    all.into_iter().filter_map(|p| p.tcp).map(|t| t.snmp_community).filter(|c| c.len() > 3 && !c.eq_ignore_ascii_case("public")).collect()
}

#[test]
#[ignore]
fn size_estimate_is_close() {
    use printers_backup::estimate::Sizes;
    let p: Vec<_> = scan().unwrap().0.into_iter().filter(|p| p.kind != Kind::Unsupported).collect();
    let used: Vec<String> = p.iter().map(|p| p.driver.clone()).collect();
    let t = std::time::Instant::now();
    let guess = Sizes::measure(&used).unwrap().total(used.iter().map(|s| s.as_str()), true);
    let took = t.elapsed();
    let file = std::env::temp_dir().join("PrintersBackup-size-test.pbak");
    let real = create(&p.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), &file, true, &Print).unwrap().size;
    std::fs::remove_file(&file).unwrap();
    println!("szacunek {guess:?} w {took:?}, naprawdę {real}");
    assert!(real <= guess.raw);
    assert!((guess.packed as f64 / real as f64 - 1.0).abs() < 0.25);
}
