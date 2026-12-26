#![windows_subsystem = "windows"]

fn main() {
    printers_backup::i18n::detect();
    // Tak program uruchamia sam siebie po nadaniu uprawnień administratora.
    let args: Vec<_> = std::env::args_os().collect();
    let file = match args.as_slice() {
        [_, flag, file] if flag == "--restore" => Some(std::path::PathBuf::from(file)),
        _ => None,
    };
    #[cfg(feature = "demo")]
    if std::env::var("DEMO_LANG").is_ok_and(|l| l == "en") {
        printers_backup::i18n::set_lang(printers_backup::i18n::Lang::En);
    }
    #[cfg(feature = "demo")]
    if let Some(f) = &file {
        printers_backup::demo::open_on_new_server(std::path::Path::new(f)).unwrap();
    }
    printers_backup::gui::run(file);
}
