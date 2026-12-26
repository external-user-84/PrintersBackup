//! Narzędzie testowe do piaskownicy Windows. `restore` zmienia system, dlatego działa tylko
//! na koncie piaskownicy; na zwykłym komputerze odmawia.
//!   sandbox backup <plik> [drukarka…]
//!   sandbox restore <plik> [--overwrite] [--port DRUKARKA=ADRES] [--driver DRUKARKA=STEROWNIK]
use printers_backup::{archive::Reader, backup::*, i18n, model::*, restore::*};
use std::path::Path;

struct Print;
impl Sink for Print {
    fn log(&self, l: Level, t: String) {
        println!("{l:?}: {t}");
    }
    fn progress(&self, _: usize, _: usize) {}
}

fn main() {
    i18n::set_lang(i18n::Lang::Pl);
    let a: Vec<String> = std::env::args().skip(1).collect();
    let file = Path::new(&a[1]);
    match a[0].as_str() {
        "backup" => {
            let names: Vec<String> = if a.len() > 2 { a[2..].to_vec() } else { scan().unwrap().0.into_iter().filter(|p| p.kind != Kind::Unsupported).map(|p| p.name).collect() };
            println!("{:?}", create(&names, file, true, &Print).unwrap());
        }
        "restore" => {
            assert_eq!(std::env::var("USERNAME").as_deref(), Ok("WDAGUtilityAccount"), "tylko w piaskownicy Windows");
            let pick = |flag: &str, name: &str| a.windows(2).filter(|w| w[0] == flag).find_map(|w| w[1].strip_prefix(&format!("{name}=")).map(String::from));
            let m = Reader::open(file).unwrap().manifest;
            let t = Target::load().unwrap();
            let mut jobs = Vec::new();
            for (index, p) in m.printers.iter().enumerate() {
                println!("plan: {} | {:?} | {:?}", p.name, driver_state(&m, &p.driver, &t), proposed_port(p, &m, &t));
                jobs.push(Job { index, port: pick("--port", &p.name), driver: pick("--driver", &p.name) });
            }
            let o = Options { overwrite: a.iter().any(|x| x == "--overwrite"), shares: true, permissions: true, accounts: true, default_printer: true };
            println!("{:#?}", run(file, &jobs, o, 0, &Print));
        }
        // Próba różnych sposobów zapisu ustawień domyślnych: sandbox devmode <plik> DRUKARKA
        "devmode" => {
            assert_eq!(std::env::var("USERNAME").as_deref(), Ok("WDAGUtilityAccount"), "tylko w piaskownicy Windows");
            use printers_backup::spooler::*;
            use windows_sys::Win32::Graphics::Printing::*;
            let m = Reader::open(file).unwrap().manifest;
            let p = m.printers.iter().find(|p| p.name == a[2]).unwrap();
            let want = &p.devmode.as_ref().unwrap().0;
            let h = PrinterHandle::open(Some(&p.name), PRINTER_ALL_ACCESS).unwrap();
            let show = |t: &str| {
                let g = h.devmode(8).unwrap();
                let diff: Vec<usize> = (64..g.len().min(want.len())).filter(|&i| g[i] != want[i]).collect();
                println!("{t}: {} B, duplex {} (ma byc {}), rozne {} {:?}", g.len(), g[94], want[94], diff.len(), &diff[..diff.len().min(12)]);
            };
            show("na starcie");
            let mut b = to_aligned(want);
            let i8 = PRINTER_INFO_8W { pDevMode: b.as_mut_ptr().cast() };
            println!("poziom 8: {:?}", unsafe { h.set(8, &i8) });
            show("po poziomie 8");
            let cur = h.get(2).unwrap();
            let mut i2 = unsafe { std::ptr::read(cur.as_ptr().cast::<PRINTER_INFO_2W>()) };
            i2.pDevMode = b.as_mut_ptr().cast();
            i2.pSecurityDescriptor = std::ptr::null_mut();
            println!("poziom 2: {:?}", unsafe { h.set(2, &i2) });
            show("po poziomie 2");
            match h.merge_devmode(&p.name, want) {
                Ok(x) => println!("sterownik: {} B, duplex {}, rozne {}", x.len(), x[94], (64..x.len().min(want.len())).filter(|&i| x[i] != want[i]).count()),
                Err(e) => println!("sterownik: {e}"),
            }
        }
        _ => panic!("backup | restore | devmode"),
    }
}
