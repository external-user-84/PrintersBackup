//! Okno programu na czystym Win32, żeby działało też na serwerach bez akceleracji grafiki i przez RDP.
use crate::backup::{self, Level, Sink};
use crate::i18n::{Lang, lang, set_lang};
use crate::model::*;
use crate::winutil::*;
use crate::archive::Reader;
use crate::restore::{self, DriverState, Options, Target};
use crate::estimate::{self, Sizes};
use crate::{diag, tr, trf};
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ID_LANG: usize = 101;
const ID_ADMIN: usize = 102;
const ID_LIST: usize = 103;
const ID_ALL: usize = 104;
const ID_NONE: usize = 105;
const ID_REFRESH: usize = 106;
const ID_DRIVERS: usize = 107;
const ID_DIAG: usize = 108;
const ID_BACKUP: usize = 109;
const ID_LOG: usize = 110;
const ID_TAB: usize = 111;
const ID_OPEN: usize = 112;
const ID_RLIST: usize = 113;
const ID_RALL: usize = 114;
const ID_RNONE: usize = 115;
const ID_PORT: usize = 116;
const ID_DRIVER: usize = 117;
const ID_APPLY: usize = 118;
const ID_CONFLICT: usize = 119;
const ID_SAVELOG: usize = 120;
const ID_RESTORE: usize = 121;
const ID_ABOUT: usize = 122;
const AUTHOR: &str = "Jakub Górny";
const REPOSITORY: &str = "https://github.com/external-user-84/PrintersBackup";
const WM_WORKER: u32 = WM_APP + 1;
// Style pola STATIC, których nie ma w windows-sys.
const SS_NOPREFIX: u32 = 0x80;
const SS_ENDELLIPSIS: u32 = 0x4000;

/// Komunikaty z wątku roboczego do okna.
enum Event {
    Log(Level, String),
    Progress(usize, usize),
    Sizes(Sizes),
    Done(Job, std::result::Result<String, String>),
}

#[derive(Clone)]
enum Job {
    Backup(PathBuf),
    Diag(PathBuf),
    Restore,
}

/// Wczytana kopia i decyzje użytkownika dla każdej drukarki.
struct Loaded {
    path: PathBuf,
    manifest: Manifest,
    target: Target,
    rows: Vec<Row>,
}

#[derive(Clone, Default)]
struct Row {
    port: Option<String>,
    driver: Option<String>,
}

struct WindowSink(isize);

impl WindowSink {
    fn post(&self, e: Event) {
        let p = Box::into_raw(Box::new(e));
        if unsafe { PostMessageW(self.0 as HWND, WM_WORKER, 0, p as LPARAM) } == 0 {
            // Okno już nie istnieje, więc nikt inny tej pamięci nie zwolni.
            drop(unsafe { Box::from_raw(p) });
        }
    }
}
impl Sink for WindowSink {
    fn log(&self, level: Level, text: String) {
        self.post(Event::Log(level, text));
    }
    fn progress(&self, done: usize, total: usize) {
        self.post(Event::Progress(done, total));
    }
}

#[derive(Default)]
struct Ui {
    dpi: u32,
    font: isize,
    info: isize,
    lang: isize,
    admin: isize,
    about: isize,
    list: isize,
    all: isize,
    none: isize,
    refresh: isize,
    drivers: isize,
    diag: isize,
    backup: isize,
    log: isize,
    bar: isize,
    tab: isize,
    open: isize,
    file: isize,
    rlist: isize,
    rall: isize,
    rnone: isize,
    port_label: isize,
    port: isize,
    driver_label: isize,
    driver: isize,
    apply: isize,
    conflict_label: isize,
    conflict: isize,
    shares: isize,
    permissions: isize,
    accounts: isize,
    default_printer: isize,
    savelog: isize,
    restore: isize,
    page: usize,
    size: isize,
    sizes: Option<Sizes>,
    loaded: Option<Loaded>,
    system: SystemInfo,
    printers: Vec<Printer>,
    busy: bool,
    filling: bool,
}

thread_local!(static UI: RefCell<Ui> = RefCell::new(Ui::default()));

fn h(x: isize) -> HWND {
    x as HWND
}

/// Odczyt pola stanu bez trzymania blokady podczas wywołań Win32, które wracają do okna.
fn ui<R>(f: impl FnOnce(&mut Ui) -> R) -> R {
    UI.with(|u| f(&mut u.borrow_mut()))
}

fn set_text(w: isize, s: &str) {
    let t = wide(s);
    unsafe { SetWindowTextW(h(w), t.as_ptr()) };
}

fn message(owner: HWND, text: &str, flags: MESSAGEBOX_STYLE) -> i32 {
    let (t, c) = (wide(text), wide("PrintersBackup"));
    unsafe { MessageBoxW(owner, t.as_ptr(), c.as_ptr(), flags) }
}

impl Ui {
    fn page_controls(&self) -> [Vec<isize>; 2] {
        [
            vec![self.list, self.all, self.none, self.refresh, self.drivers, self.size, self.diag, self.backup],
            vec![
                self.open, self.file, self.rlist, self.rall, self.rnone, self.port_label, self.port, self.driver_label, self.driver, self.apply,
                self.conflict_label, self.conflict, self.shares, self.permissions, self.accounts, self.default_printer, self.savelog, self.restore,
            ],
        ]
    }
}

/// `restore_file`: kopia do otwarcia od razu, po ponownym uruchomieniu z uprawnieniami administratora.
pub fn run(restore_file: Option<PathBuf>) {
    unsafe {
        CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let icc = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES | ICC_TAB_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES };
        InitCommonControlsEx(&icc);
        let inst = GetModuleHandleW(null());
        let class = wide("PrintersBackupWindow");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hIcon: LoadIconW(inst, 1 as *const u16),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let title = wide(&format!("PrintersBackup {}", env!("CARGO_PKG_VERSION")));
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            680,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            message(null_mut(), &Error::last().text, MB_ICONERROR);
            return;
        }
        let dpi = window_dpi(hwnd) as i32;
        SetWindowPos(hwnd, null_mut(), 0, 0, 1060 * dpi / 96, 740 * dpi / 96, SWP_NOMOVE | SWP_NOZORDER);
        ShowWindow(hwnd, SW_SHOWNORMAL);
        reload(hwnd);
        if let Some(f) = restore_file {
            show_page(hwnd, 1);
            load_backup(hwnd, f);
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        CoUninitialize();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                create_controls(hwnd);
                apply_texts();
                0
            }
            WM_SIZE => {
                layout(hwnd);
                0
            }
            WM_GETMINMAXINFO => {
                let dpi = ui_try_dpi();
                let m = &mut *(lp as *mut MINMAXINFO);
                m.ptMinTrackSize = POINT { x: 980 * dpi / 96, y: 600 * dpi / 96 };
                0
            }
            WM_DPICHANGED => {
                let r = &*(lp as *const RECT);
                set_fonts((wp & 0xffff) as u32);
                SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                layout(hwnd);
                0
            }
            WM_CTLCOLORSTATIC => {
                let dc = wp as HDC;
                SetBkColor(dc, GetSysColor(COLOR_WINDOW));
                SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
                GetSysColorBrush(COLOR_WINDOW) as LRESULT
            }
            WM_COMMAND => {
                command(hwnd, wp & 0xffff, (wp >> 16) as u32 & 0xffff);
                0
            }
            WM_NOTIFY => notify(hwnd, &*(lp as *const NMHDR), lp),
            WM_WORKER => {
                worker_event(hwnd, *Box::from_raw(lp as *mut Event));
                0
            }
            WM_CLOSE => {
                let ask = ui(|u| u.busy);
                let text = tr!("Trwa praca. Przerwać i zamknąć program?", "Work is in progress. Stop it and close?");
                if !ask || message(hwnd, text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// WM_GETMINMAXINFO przychodzi także w trakcie innych wywołań, stąd ostrożny odczyt.
fn window_dpi(hwnd: HWND) -> u32 {
    #[cfg(feature = "demo")]
    if let Some(d) = std::env::var("DEMO_DPI").ok().and_then(|d| d.parse().ok()) {
        return d;
    }
    unsafe { GetDpiForWindow(hwnd) }
}

fn ui_try_dpi() -> i32 {
    UI.with(|u| u.try_borrow().map_or(96, |u| u.dpi.max(96))) as i32
}

unsafe fn control(parent: HWND, class: &str, style: u32, ex: u32, id: usize) -> isize {
    let c = wide(class);
    unsafe { CreateWindowExW(ex, c.as_ptr(), null(), WS_CHILD | WS_VISIBLE | style, 0, 0, 10, 10, parent, id as HMENU, GetModuleHandleW(null()), null()) as isize }
}

unsafe fn create_controls(hwnd: HWND) {
    unsafe {
        let button = WS_TABSTOP | BS_PUSHBUTTON as u32;
        let info = control(hwnd, "STATIC", SS_NOPREFIX | SS_ENDELLIPSIS, 0, 0);
        let admin = control(hwnd, "BUTTON", button, 0, ID_ADMIN);
        let about = control(hwnd, "BUTTON", button, 0, ID_ABOUT);
        let lang_box = control(hwnd, "COMBOBOX", WS_TABSTOP | CBS_DROPDOWNLIST as u32, 0, ID_LANG);
        let list = control(hwnd, "SysListView32", WS_TABSTOP | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_NOSORTHEADER, WS_EX_CLIENTEDGE, ID_LIST);
        let all = control(hwnd, "BUTTON", button, 0, ID_ALL);
        let none = control(hwnd, "BUTTON", button, 0, ID_NONE);
        let refresh = control(hwnd, "BUTTON", button, 0, ID_REFRESH);
        let drivers = control(hwnd, "BUTTON", WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, ID_DRIVERS);
        let diag = control(hwnd, "BUTTON", button, 0, ID_DIAG);
        let backup = control(hwnd, "BUTTON", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, 0, ID_BACKUP);
        let log = control(hwnd, "EDIT", WS_TABSTOP | WS_VSCROLL | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32, WS_EX_CLIENTEDGE, ID_LOG);
        let bar = control(hwnd, "msctls_progress32", 0, 0, 0);

        let checkbox = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
        let tab = control(hwnd, "SysTabControl32", WS_TABSTOP | WS_CLIPSIBLINGS, 0, ID_TAB);
        let label = |ellipsis: u32| control(hwnd, "STATIC", SS_NOPREFIX | ellipsis, 0, 0);
        let open = control(hwnd, "BUTTON", button, 0, ID_OPEN);
        let file = label(SS_ENDELLIPSIS);
        let rlist = control(hwnd, "SysListView32", WS_TABSTOP | LVS_REPORT | LVS_SHOWSELALWAYS | LVS_NOSORTHEADER, WS_EX_CLIENTEDGE, ID_RLIST);
        let rall = control(hwnd, "BUTTON", button, 0, ID_RALL);
        let rnone = control(hwnd, "BUTTON", button, 0, ID_RNONE);
        let port_label = label(0);
        let port = control(hwnd, "COMBOBOX", WS_TABSTOP | WS_VSCROLL | (CBS_DROPDOWN | CBS_AUTOHSCROLL) as u32, 0, ID_PORT);
        let driver_label = label(0);
        let driver = control(hwnd, "COMBOBOX", WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32, 0, ID_DRIVER);
        let apply = control(hwnd, "BUTTON", button, 0, ID_APPLY);
        let size = label(0);
        let conflict_label = label(0);
        let conflict = control(hwnd, "COMBOBOX", WS_TABSTOP | CBS_DROPDOWNLIST as u32, 0, ID_CONFLICT);
        let shares = control(hwnd, "BUTTON", checkbox, 0, 0);
        let permissions = control(hwnd, "BUTTON", checkbox, 0, 0);
        let accounts = control(hwnd, "BUTTON", checkbox, 0, 0);
        let default_printer = control(hwnd, "BUTTON", checkbox, 0, 0);
        let savelog = control(hwnd, "BUTTON", button, 0, ID_SAVELOG);
        let restore = control(hwnd, "BUTTON", button, 0, ID_RESTORE);
        for c in [shares, permissions, accounts, default_printer] {
            SendMessageW(h(c), BM_SETCHECK, BST_CHECKED as usize, 0);
        }

        for l in ["Polski", "English"] {
            let t = wide(l);
            SendMessageW(h(lang_box), CB_ADDSTRING, 0, t.as_ptr() as LPARAM);
        }
        SendMessageW(h(lang_box), CB_SETCURSEL, (lang() == Lang::En) as usize, 0);
        SendMessageW(h(drivers), BM_SETCHECK, BST_CHECKED as usize, 0);
        SendMessageW(h(log), EM_SETLIMITTEXT, 0, 0);
        if is_elevated() {
            ShowWindow(h(admin), SW_HIDE);
        } else {
            SendMessageW(h(admin), BCM_SETSHIELD, 0, 1);
        }
        let explorer = wide("Explorer");
        let ex = LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER | LVS_EX_LABELTIP;
        // Kolumna utworzona bez tekstu nie pokazałaby nagłówka ustawionego później.
        let blank = wide(" ");
        for (l, columns) in [(list, 6), (rlist, 4)] {
            SetWindowTheme(h(l), explorer.as_ptr(), null());
            SendMessageW(h(l), LVM_SETEXTENDEDLISTVIEWSTYLE, ex as usize, ex as LPARAM);
            for i in 0..columns {
                let c = LVCOLUMNW { mask: LVCF_WIDTH | LVCF_SUBITEM | LVCF_TEXT | LVCF_FMT, cx: 100, iSubItem: i, pszText: blank.as_ptr() as *mut u16, ..std::mem::zeroed() };
                SendMessageW(h(l), LVM_INSERTCOLUMNW, i as usize, &raw const c as LPARAM);
            }
        }
        for i in 0..2 {
            let t = TCITEMW { mask: TCIF_TEXT, pszText: blank.as_ptr() as *mut u16, ..std::mem::zeroed() };
            SendMessageW(h(tab), TCM_INSERTITEMW, i, &raw const t as LPARAM);
        }
        let system = system_info();
        ui(|u| {
            *u = Ui {
                info, lang: lang_box, admin, about, list, all, none, refresh, drivers, diag, backup, log, bar, tab, open, file, rlist, rall, rnone, port_label, port,
                driver_label, driver, apply, conflict_label, conflict, shares, permissions, accounts, default_printer, savelog, restore, size, system,
                ..Default::default()
            };
        });
        show_page(hwnd, 0);
        set_fonts(window_dpi(hwnd));
    }
}

fn set_fonts(dpi: u32) {
    unsafe {
        let mut m: NONCLIENTMETRICSW = std::mem::zeroed();
        m.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, m.cbSize, (&raw mut m).cast(), 0, dpi);
        let font = CreateFontIndirectW(&m.lfMessageFont) as isize;
        let (old, controls) = ui(|u| {
            let old = std::mem::replace(&mut u.font, font);
            u.dpi = dpi;
            let mut all = vec![u.info, u.lang, u.admin, u.about, u.log, u.tab];
            all.extend(u.page_controls().concat());
            (old, all)
        });
        for c in controls {
            SendMessageW(h(c), WM_SETFONT, font as usize, 1);
        }
        if old != 0 {
            DeleteObject(old as HGDIOBJ);
        }
    }
}

fn show_page(hwnd: HWND, page: usize) {
    let (tab, pages) = ui(|u| {
        u.page = page;
        (u.tab, u.page_controls())
    });
    unsafe { SendMessageW(h(tab), TCM_SETCURSEL, page, 0) };
    for (i, controls) in pages.iter().enumerate() {
        for c in controls {
            unsafe { ShowWindow(h(*c), if i == page { SW_SHOWNA } else { SW_HIDE }) };
        }
    }
    unsafe { InvalidateRect(hwnd, null(), 1) };
}

fn layout(hwnd: HWND) {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut r);
        let (moves, widths) = ui(|u| {
            let s = |x: i32| x * u.dpi.max(96) as i32 / 96;
            let (w, bottom, m, bh) = (r.right, r.bottom, s(16), s(28));
            let inner = w - 2 * m;
            let log_h = s(130);
            let bar_y = bottom - s(12) - s(6);
            let log_y = bar_y - s(8) - log_h;
            let (top, row) = (s(84), log_y - s(10) - bh);
            let mut v = vec![
                (u.info, m, s(17), inner - s(474), s(20)),
                (u.about, w - m - s(110) - s(8) - s(110), s(11), s(110), bh),
                (u.lang, w - m - s(110), s(13), s(110), s(200)),
                (u.admin, w - m - s(110) - s(8) - s(110) - s(8) - s(220), s(11), s(220), bh),
                (u.tab, m, s(48), inner, s(28)),
                (u.log, m, log_y, inner, log_h),
                (u.bar, m, bar_y, inner, s(6)),
                (u.list, m, top, inner, row - s(38) - top),
                (u.size, m, row - s(27), inner, s(20)),
            ];
            // Rząd kontrolek od lewej: (okno, szerokość, przesunięcie w dół); etykiety i pola wyboru są niższe od przycisków.
            let mut line = |y: i32, items: &[(isize, i32, i32)]| {
                let mut x = m;
                for (c, cw, dy) in items {
                    v.push((*c, x, y + s(*dy), s(*cw), bh));
                    x += s(*cw) + s(8);
                }
            };
            line(row, &[(u.all, 120, 0), (u.none, 120, 0), (u.refresh, 90, 0), (u.drivers, 160, 0)]);
            let (edit, opts) = (row - 2 * (bh + s(8)), row - (bh + s(8)));
            line(edit, &[(u.rall, 120, 0), (u.rnone, 120, 0), (u.port_label, 150, 5), (u.port, 190, 2), (u.driver_label, 62, 5), (u.driver, 226, 2), (u.apply, 90, 0)]);
            line(opts, &[(u.conflict_label, 190, 5), (u.conflict, 170, 2), (u.shares, 110, 0), (u.permissions, 105, 0), (u.accounts, 165, 0), (u.default_printer, 150, 0)]);
            line(top, &[(u.open, 170, 0)]);
            v.push((u.file, m + s(182), top + s(5), inner - s(182), s(20)));
            v.push((u.rlist, m, top + bh + s(8), inner, edit - s(10) - top - bh - s(8)));
            v.push((u.backup, w - m - s(170), row, s(170), bh));
            v.push((u.diag, w - m - s(170) - s(8) - s(170), row, s(170), bh));
            v.push((u.restore, w - m - s(170), row, s(170), bh));
            v.push((u.savelog, w - m - s(170) - s(8) - s(170), row, s(170), bh));
            // Listy rozwijane potrzebują zapasu wysokości na rozwinięcie.
            for x in v.iter_mut().filter(|x| [u.port, u.driver, u.conflict].contains(&x.0)) {
                x.4 = s(300);
            }
            // Szerokości kolumn w procentach, z zapasem na pasek przewijania.
            let lw = inner - s(24);
            let mut cw: Vec<(isize, usize, i32)> = [25, 25, 16, 13, 10, 11].iter().enumerate().map(|(i, p)| (u.list, i, lw * p / 100)).collect();
            cw.extend([24, 25, 20, 31].iter().enumerate().map(|(i, p)| (u.rlist, i, lw * p / 100)));
            (v, cw)
        });
        for (c, x, y, w, hh) in moves {
            SetWindowPos(h(c), null_mut(), x, y, w, hh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        for (l, i, w) in widths {
            SendMessageW(h(l), LVM_SETCOLUMNWIDTH, i, w as LPARAM);
        }
        InvalidateRect(hwnd, null(), 1);
    }
}

fn set_columns(list: isize, names: &[&str]) {
    for (i, c) in names.iter().enumerate() {
        let t = wide(c);
        unsafe {
            let c = LVCOLUMNW { mask: LVCF_TEXT, pszText: t.as_ptr() as *mut u16, ..std::mem::zeroed() };
            SendMessageW(h(list), LVM_SETCOLUMNW, i, &raw const c as LPARAM);
        }
    }
}

fn apply_texts() {
    let (texts, info, tab, conflict, list, rlist) = ui(|u| {
        let s = &u.system;
        let info = format!("{}  ·  {} ({} {})", s.computer, s.os_name, tr!("kompilacja", "build"), s.build);
        let v = [
            (u.admin, tr!("Uruchom jako administrator", "Run as administrator")),
            (u.about, tr!("O aplikacji…", "About…")),
            (u.all, tr!("Zaznacz wszystkie", "Select all")),
            (u.none, tr!("Odznacz wszystkie", "Clear all")),
            (u.refresh, tr!("Odśwież", "Refresh")),
            (u.drivers, tr!("Dołącz sterowniki", "Include drivers")),
            (u.diag, tr!("Zapisz diagnostykę…", "Save diagnostics…")),
            (u.open, tr!("Wybierz plik kopii…", "Choose backup file…")),
            (u.rall, tr!("Zaznacz wszystkie", "Select all")),
            (u.rnone, tr!("Odznacz wszystkie", "Clear all")),
            (u.port_label, tr!("Podświetlone:   port", "Highlighted:   port")),
            (u.driver_label, tr!("sterownik", "driver")),
            (u.apply, tr!("Zastosuj", "Apply")),
            (u.conflict_label, tr!("Gdy drukarka już istnieje:", "If the printer already exists:")),
            (u.shares, tr!("Udostępnianie", "Sharing")),
            (u.permissions, tr!("Uprawnienia", "Permissions")),
            (u.accounts, tr!("Ustawienia kont", "Account settings")),
            (u.default_printer, tr!("Drukarka domyślna", "Default printer")),
            (u.savelog, tr!("Zapisz dziennik…", "Save log…")),
        ];
        (v, info, u.tab, u.conflict, u.list, u.rlist)
    });
    for (c, t) in texts {
        set_text(c, t);
    }
    set_text(ui(|u| u.info), &info);
    for (i, t) in [tr!("Kopia zapasowa", "Backup"), tr!("Przywracanie", "Restore")].iter().enumerate() {
        let t = wide(t);
        let item = TCITEMW { mask: TCIF_TEXT, pszText: t.as_ptr() as *mut u16, ..unsafe { std::mem::zeroed() } };
        unsafe { SendMessageW(h(tab), TCM_SETITEMW, i, &raw const item as LPARAM) };
    }
    fill_combo(conflict, &[tr!("pomiń ją", "skip it"), tr!("nadpisz ustawienia", "overwrite settings")], Some(conflict_choice(conflict)));
    if lang() == Lang::Pl {
        set_columns(list, &["Drukarka", "Sterownik", "Port", "Adres", "Udział", "Uwagi"]);
        set_columns(rlist, &["Drukarka", "Sterownik", "Port docelowy", "Co się stanie"]);
    } else {
        set_columns(list, &["Printer", "Driver", "Port", "Address", "Share", "Notes"]);
        set_columns(rlist, &["Printer", "Driver", "Target port", "What will happen"]);
    }
    update_count();
    refresh_restore();
}

fn conflict_choice(c: isize) -> usize {
    unsafe { SendMessageW(h(c), CB_GETCURSEL, 0, 0) }.max(0) as usize
}

fn fill_combo<S: AsRef<str>>(c: isize, items: &[S], select: Option<usize>) {
    unsafe {
        SendMessageW(h(c), CB_RESETCONTENT, 0, 0);
        for i in items {
            let t = wide(i.as_ref());
            SendMessageW(h(c), CB_ADDSTRING, 0, t.as_ptr() as LPARAM);
        }
        SendMessageW(h(c), CB_SETCURSEL, select.unwrap_or(usize::MAX), 0);
    }
}

fn note(k: Kind) -> &'static str {
    match k {
        Kind::Normal => "",
        Kind::System => tr!("systemowa", "built-in"),
        Kind::Connection => tr!("z serwera", "connection"),
        Kind::Unsupported => tr!("pomijana", "not movable"),
    }
}

fn reload(hwnd: HWND) {
    match backup::scan() {
        Err(e) => {
            ui(|u| u.printers.clear());
            fill(&[]);
            append_log(Level::Error, &e.text);
            message(hwnd, &e.text, MB_ICONERROR);
        }
        Ok((printers, ports)) => {
            let n = printers.len();
            append_log(Level::Info, &trf!("Znaleziono drukarki: {n}", "Printers found: {n}"));
            if !is_elevated() {
                append_log(
                    Level::Info,
                    tr!(
                        "Program działa bez uprawnień administratora. Na serwerze uruchom go jako administrator, żeby odczytać także drukarki z ograniczonym dostępem.",
                        "Running without administrator rights. On a server, run it as administrator to also read printers with restricted access."
                    ),
                );
            }
            let rows: Vec<_> = printers
                .iter()
                .map(|p| {
                    let host = ports.iter().find(|x| x.name == p.port).and_then(|x| x.tcp.as_ref()).map_or(String::new(), |t| t.host.clone());
                    (p.clone(), host)
                })
                .collect();
            let mut used: Vec<String> = printers.iter().filter(|p| p.kind != Kind::Unsupported && p.kind != Kind::Connection).map(|p| p.driver.clone()).collect();
            used.dedup();
            ui(|u| {
                u.printers = printers;
                u.sizes = None;
            });
            // Pomiar pakietów na serwerze trwa kilka sekund, więc nie blokuje okna.
            let sink = WindowSink(hwnd as isize);
            std::thread::spawn(move || sink.post(Event::Sizes(Sizes::measure(&used).unwrap_or_default())));
            fill(&rows);
        }
    }
    update_count();
}

fn fill(rows: &[(Printer, String)]) {
    let list = ui(|u| {
        u.filling = true;
        u.list
    });
    unsafe {
        SendMessageW(h(list), WM_SETREDRAW, 0, 0);
        SendMessageW(h(list), LVM_DELETEALLITEMS, 0, 0);
        for (i, (p, host)) in rows.iter().enumerate() {
            insert_row(list, i, &[&p.name, &p.driver, &p.port, host, &p.share_name, note(p.kind)]);
            check(list, i, p.kind == Kind::Normal || p.kind == Kind::Connection);
        }
        SendMessageW(h(list), WM_SETREDRAW, 1, 0);
        InvalidateRect(h(list), null(), 1);
    }
    ui(|u| u.filling = false);
}

fn insert_row(list: isize, i: usize, cells: &[&str]) {
    for (c, s) in cells.iter().enumerate() {
        let t = wide(s);
        unsafe {
            let it = LVITEMW { mask: LVIF_TEXT, iItem: i as i32, iSubItem: c as i32, pszText: t.as_ptr() as *mut u16, ..std::mem::zeroed() };
            SendMessageW(h(list), if c == 0 { LVM_INSERTITEMW } else { LVM_SETITEMW }, 0, &raw const it as LPARAM);
        }
    }
}

fn set_cell(list: isize, i: usize, column: i32, text: &str) {
    let t = wide(text);
    let it = LVITEMW { iSubItem: column, pszText: t.as_ptr() as *mut u16, ..unsafe { std::mem::zeroed() } };
    unsafe { SendMessageW(h(list), LVM_SETITEMTEXTW, i, &raw const it as LPARAM) };
}

fn is_checked(list: isize, i: usize) -> bool {
    unsafe { SendMessageW(h(list), LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK as LPARAM) >> 12 == 2 }
}

fn check(list: isize, i: usize, on: bool) {
    // Pole wyboru to „obrazek stanu”: 1 = puste, 2 = zaznaczone (przesunięte o 12 bitów).
    let it = LVITEMW { stateMask: LVIS_STATEIMAGEMASK, state: if on { 2 << 12 } else { 1 << 12 }, ..unsafe { std::mem::zeroed() } };
    unsafe { SendMessageW(h(list), LVM_SETITEMSTATE, i, &raw const it as LPARAM) };
}

fn selected() -> Vec<String> {
    let (list, names) = ui(|u| (u.list, u.printers.iter().map(|p| p.name.clone()).collect::<Vec<_>>()));
    names
        .into_iter()
        .enumerate()
        .filter(|(i, _)| is_checked(list, *i))
        .map(|(_, n)| n)
        .collect()
}

/// Przewidywany rozmiar kopii zaznaczonych drukarek; `None`, dopóki trwa pomiar.
fn predicted() -> Option<estimate::Size> {
    let names = selected();
    let box_ = ui(|u| u.drivers);
    let with = unsafe { SendMessageW(h(box_), BM_GETCHECK, 0, 0) } == BST_CHECKED as LRESULT;
    ui(|u| {
        let used = u.printers.iter().filter(|p| names.contains(&p.name)).map(|p| p.driver.as_str());
        u.sizes.as_ref().map(|s| s.total(used, with))
    })
}

fn show_size() {
    let text = match predicted() {
        None => tr!("Przewidywany rozmiar pliku kopii: obliczam…", "Expected backup file size: calculating…").to_string(),
        Some(s) if s.raw == 0 => String::new(),
        Some(s) => {
            let (a, b) = (estimate::show(s.packed), estimate::show(s.raw));
            trf!("Przewidywany rozmiar pliku kopii: ok. {a} (na pewno nie więcej niż {b})", "Expected backup file size: about {a} (never more than {b})")
        }
    };
    set_text(ui(|u| u.size), &text);
}

fn update_count() {
    show_size();
    let (n, m) = (selected().len(), restore_selection().len());
    let (b, r, busy) = ui(|u| (u.backup, u.restore, u.busy));
    set_text(b, &trf!("Utwórz kopię ({n})…", "Create backup ({n})…"));
    set_text(r, &trf!("Przywróć ({m})…", "Restore ({m})…"));
    unsafe {
        EnableWindow(h(b), (n > 0 && !busy) as i32);
        EnableWindow(h(r), (m > 0 && !busy && is_elevated()) as i32);
    }
}

fn append_log(level: Level, text: &str) {
    let mark = match level {
        Level::Info => "",
        Level::Ok => "✓ ",
        Level::Warn => tr!("UWAGA: ", "WARNING: "),
        Level::Error => tr!("BŁĄD: ", "ERROR: "),
    };
    let time = now();
    let t = wide(&format!("{}  {mark}{text}\r\n", &time[11..]));
    let log = ui(|u| u.log);
    unsafe {
        let n = GetWindowTextLengthW(h(log)) as usize;
        SendMessageW(h(log), EM_SETSEL, n, n as LPARAM);
        SendMessageW(h(log), EM_REPLACESEL, 0, t.as_ptr() as LPARAM);
    }
}

unsafe fn notify(hwnd: HWND, n: &NMHDR, lp: LPARAM) -> LRESULT {
    let Ok((list, rlist, tab, busy, filling)) = UI.with(|u| u.try_borrow().map(|u| (u.list, u.rlist, u.tab, u.busy, u.filling))) else { return 0 };
    if n.hwndFrom == h(tab) {
        if n.code == TCN_SELCHANGING {
            return busy as LRESULT;
        }
        if n.code == TCN_SELCHANGE {
            show_page(hwnd, unsafe { SendMessageW(h(tab), TCM_GETCURSEL, 0, 0) } as usize);
        }
        return 0;
    }
    let restore_page = n.hwndFrom == h(rlist);
    if !restore_page && n.hwndFrom != h(list) || n.code != LVN_ITEMCHANGING && n.code != LVN_ITEMCHANGED {
        return 0;
    }
    let v = unsafe { &*(lp as *const NMLISTVIEW) };
    if v.uChanged & LVIF_STATE == 0 {
        return 0;
    }
    let changed = v.uNewState ^ v.uOldState;
    if changed & LVIS_STATEIMAGEMASK != 0 {
        if n.code == LVN_ITEMCHANGING {
            // Drukarek, których nie da się przenieść, nie można zaznaczyć.
            let blocked = !restore_page && ui(|u| u.printers.get(v.iItem as usize).is_some_and(|p| p.kind == Kind::Unsupported));
            return (blocked && v.uNewState & LVIS_STATEIMAGEMASK == 2 << 12) as LRESULT;
        }
        if !filling && !busy {
            update_count();
        }
    }
    if restore_page && !filling && n.code == LVN_ITEMCHANGED && changed & LVIS_SELECTED != 0 {
        show_highlighted();
    }
    0
}

fn command(hwnd: HWND, id: usize, code: u32) {
    match id {
        ID_LANG if code == CBN_SELCHANGE => {
            let c = ui(|u| u.lang);
            let i = unsafe { SendMessageW(h(c), CB_GETCURSEL, 0, 0) };
            set_lang(if i == 0 { Lang::Pl } else { Lang::En });
            apply_texts();
            let (list, kinds) = ui(|u| (u.list, u.printers.iter().map(|p| p.kind).collect::<Vec<_>>()));
            for (i, k) in kinds.into_iter().enumerate() {
                set_cell(list, i, 5, note(k));
            }
        }
        ID_ADMIN => {
            restart_as_admin(hwnd, None);
        }
        ID_ABOUT => about(hwnd),
        ID_OPEN => {
            if let Some(p) = ask_file(hwnd, None, FILE_EXT, tr!("Kopia PrintersBackup", "PrintersBackup file")) {
                open_backup(hwnd, p);
            }
        }
        ID_RALL | ID_RNONE => {
            let (list, n) = ui(|u| (u.rlist, u.loaded.as_ref().map_or(0, |l| l.rows.len())));
            (0..n).for_each(|i| check(list, i, id == ID_RALL));
        }
        ID_APPLY => apply_choice(hwnd),
        ID_CONFLICT if code == CBN_SELCHANGE => refresh_restore(),
        ID_SAVELOG => {
            if let Some(p) = ask_save(hwnd, tr!("PrintersBackup-dziennik", "PrintersBackup-log"), "txt", tr!("Dziennik", "Log")) {
                let log = ui(|u| u.log);
                let n = unsafe { GetWindowTextLengthW(h(log)) } as usize + 1;
                let mut b = vec![0u16; n];
                unsafe { GetWindowTextW(h(log), b.as_mut_ptr(), n as i32) };
                if let Err(e) = std::fs::write(&p, format!("\u{feff}{}", from_buf(&b))) {
                    message(hwnd, &e.to_string(), MB_ICONERROR);
                }
            }
        }
        ID_RESTORE => begin_restore(hwnd),
        ID_ALL | ID_NONE => {
            let (list, n) = ui(|u| (u.list, u.printers.len()));
            (0..n).for_each(|i| check(list, i, id == ID_ALL));
        }
        ID_DRIVERS => show_size(),
        ID_REFRESH => reload(hwnd),
        ID_DIAG => {
            if let Some(p) = ask_save(hwnd, "PrintersBackup-diag", "txt", tr!("Raport tekstowy", "Text report")) {
                append_log(Level::Info, tr!("Zbieram informacje diagnostyczne…", "Collecting diagnostics…"));
                start(hwnd, Job::Diag(p), Vec::new(), false);
            }
        }
        ID_BACKUP => {
            let names = selected();
            let drivers = ui(|u| u.drivers);
            let with = unsafe { SendMessageW(h(drivers), BM_GETCHECK, 0, 0) } == BST_CHECKED as LRESULT;
            if names.is_empty() {
                return;
            }
            if let Some(p) = ask_save(hwnd, "PrintersBackup", FILE_EXT, tr!("Kopia PrintersBackup", "PrintersBackup file")) {
                let free = p.parent().and_then(estimate::free_space);
                if let (Some(free), Some(size)) = (free, predicted()) {
                    // 15% zapasu na niedokładność szacunku.
                    if free < size.packed + size.packed / 7 {
                        let (need, have) = (estimate::show(size.packed), estimate::show(free));
                        let q = trf!("Na wybranym dysku jest {have} wolnego miejsca, a kopia zajmie ok. {need}. Zapisać mimo to?", "The selected drive has {have} free and the backup needs about {need}. Save anyway?");
                        if message(hwnd, &q, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
                            return;
                        }
                    }
                }
                start(hwnd, Job::Backup(p), names, with);
            }
        }
        _ => {}
    }
}

fn about(hwnd: HWND) {
    let version = env!("CARGO_PKG_VERSION");
    let title = wide(tr!("O aplikacji", "About"));
    let head = wide(&format!("PrintersBackup {version}"));
    let text = wide(&trf!(
        "Kopia zapasowa i przywracanie drukarek Windows.\n\nAutor: {AUTHOR}\n<a>{REPOSITORY}</a>",
        "Backup and restore of Windows printers.\n\nAuthor: {AUTHOR}\n<a>{REPOSITORY}</a>"
    ));
    unsafe {
        let inst = GetModuleHandleW(null());
        let mut c: TASKDIALOGCONFIG = std::mem::zeroed();
        c.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
        c.hwndParent = hwnd;
        c.hInstance = inst;
        c.dwFlags = TDF_ENABLE_HYPERLINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_HICON_MAIN;
        c.dwCommonButtons = TDCBF_CLOSE_BUTTON;
        c.pszWindowTitle = title.as_ptr();
        c.Anonymous1.hMainIcon = LoadIconW(inst, 1 as *const u16);
        c.pszMainInstruction = head.as_ptr();
        c.pszContent = text.as_ptr();
        c.pfCallback = Some(about_event);
        TaskDialogIndirect(&c, null_mut(), null_mut(), null_mut());
    }
}

unsafe extern "system" fn about_event(hwnd: HWND, msg: u32, _: WPARAM, _: LPARAM, _: isize) -> i32 {
    if msg == TDN_HYPERLINK_CLICKED as u32 {
        let (verb, url) = (wide("open"), wide(REPOSITORY));
        unsafe { ShellExecuteW(hwnd, verb.as_ptr(), url.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    }
    0
}

/// Uruchamia program ponownie z uprawnieniami; `false`, gdy użytkownik odmówił.
fn restart_as_admin(hwnd: HWND, restore: Option<&PathBuf>) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let args = restore.map_or(String::new(), |p| format!("--restore \"{}\"", p.display()));
    let (verb, file, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&args));
    let r = unsafe { ShellExecuteW(hwnd, verb.as_ptr(), file.as_ptr(), args.as_ptr(), null(), SW_SHOWNORMAL) };
    if r as isize > 32 {
        unsafe { DestroyWindow(hwnd) };
        return true;
    }
    append_log(Level::Warn, tr!("Nie nadano uprawnień administratora.", "Administrator rights were not granted."));
    false
}

fn ask_save(hwnd: HWND, prefix: &str, ext: &str, kind: &str) -> Option<PathBuf> {
    let computer = ui(|u| u.system.computer.clone());
    let stamp = now()[..16].replace([' ', ':'], "-");
    ask_file(hwnd, Some(format!("{prefix}-{computer}-{stamp}.{ext}")), ext, kind)
}

/// Okno zapisu, gdy podano nazwę; inaczej okno otwierania.
fn ask_file(hwnd: HWND, save_as: Option<String>, ext: &str, kind: &str) -> Option<PathBuf> {
    let mut buf = wide(save_as.as_deref().unwrap_or(""));
    buf.resize(32768, 0);
    let filter: Vec<u16> = format!("{kind} (*.{ext})\0*.{ext}\0\0").encode_utf16().collect();
    let ext = wide(ext);
    unsafe {
        let mut o: OPENFILENAMEW = std::mem::zeroed();
        o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        o.hwndOwner = hwnd;
        o.lpstrFilter = filter.as_ptr();
        o.lpstrFile = buf.as_mut_ptr();
        o.nMaxFile = buf.len() as u32;
        o.lpstrDefExt = ext.as_ptr();
        o.Flags = OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
        let ok = if save_as.is_some() {
            o.Flags |= OFN_OVERWRITEPROMPT;
            GetSaveFileNameW(&mut o)
        } else {
            o.Flags |= OFN_FILEMUSTEXIST;
            GetOpenFileNameW(&mut o)
        };
        (ok != 0).then(|| PathBuf::from(from_buf(&buf)))
    }
}

// ---------------------------------------------------------------- przywracanie

fn open_backup(hwnd: HWND, path: PathBuf) {
    if !is_elevated() {
        let q = tr!(
            "Przywracanie wymaga uprawnień administratora. Uruchomić program ponownie jako administrator i otworzyć tę kopię?\n\n„Nie” otworzy kopię tylko do podglądu.",
            "Restoring requires administrator rights. Restart as administrator and open this backup?\n\n\"No\" opens the backup for viewing only."
        );
        match message(hwnd, q, MB_YESNOCANCEL | MB_ICONQUESTION) {
            IDYES if restart_as_admin(hwnd, Some(&path)) => return,
            IDYES | IDCANCEL => return,
            _ => {}
        }
    }
    load_backup(hwnd, path);
}

fn load_backup(hwnd: HWND, path: PathBuf) {
    let r = Reader::open(&path).and_then(|r| Target::load().map(|t| (r.manifest, t)));
    let (manifest, target) = match r {
        Ok(x) => x,
        Err(e) => {
            append_log(Level::Error, &e.text);
            message(hwnd, &e.text, MB_ICONERROR);
            return;
        }
    };
    let rows = manifest
        .printers
        .iter()
        .map(|p| {
            // Port nie do odtworzenia: podpowiadamy adres odczytany na starym komputerze.
            let (port, native) = restore::proposed_port(p, &manifest, &target);
            Row { port: (!native && p.kind != Kind::Connection).then_some(port), driver: None }
        })
        .collect::<Vec<_>>();
    let mut port_names: Vec<String> = target.ports.iter().map(|p| p.name.clone()).collect();
    port_names.sort();
    let (list, port, n) = ui(|u| {
        u.filling = true;
        (u.rlist, u.port, manifest.printers.len())
    });
    fill_combo(port, &port_names, None);
    unsafe { SendMessageW(h(list), LVM_DELETEALLITEMS, 0, 0) };
    for (i, p) in manifest.printers.iter().enumerate() {
        insert_row(list, i, &[&p.name, "", "", ""]);
        check(list, i, p.kind == Kind::Normal);
    }
    let shown = path.display();
    append_log(Level::Info, &trf!("Otwarto kopię {shown}, drukarki: {n}", "Opened backup {shown}, printers: {n}"));
    ui(|u| {
        u.loaded = Some(Loaded { path, manifest, target, rows });
        u.filling = false;
    });
    refresh_restore();
}

/// Opis zmiany dla jednego wiersza i informacja, czy wymaga działania użytkownika.
fn describe(l: &Loaded, i: usize, overwrite: bool) -> (String, String, String, bool) {
    let (p, r) = (&l.manifest.printers[i], &l.rows[i]);
    let driver = r.driver.clone().unwrap_or_else(|| p.driver.clone());
    let port = r.port.clone().unwrap_or_else(|| p.port.clone());
    let done = |s: &str, bad: bool| (driver.clone(), port.clone(), s.to_string(), bad);
    if p.kind == Kind::Connection {
        return done(tr!("Połączy z drukarką na serwerze", "Will connect to the server's printer"), false);
    }
    let exists = l.target.has_printer(&p.name);
    if exists && !overwrite {
        return done(tr!("Już istnieje, zostanie pominięta", "Already exists, will be skipped"), false);
    }
    if r.driver.is_none() {
        match restore::driver_state(&l.manifest, &p.driver, &l.target) {
            DriverState::Incompatible => return done(tr!("Sterownik nie obsługuje tego Windows: wskaż zamiennik", "Driver does not support this Windows: pick a replacement"), true),
            DriverState::Missing => return done(tr!("Brak sterownika w kopii: wskaż zamiennik", "Driver missing from the backup: pick a replacement"), true),
            _ => {}
        }
    }
    if port.is_empty() {
        return done(tr!("Wskaż port albo adres IP drukarki", "Enter the printer's port or IP address"), true);
    }
    if r.port.is_some() {
        let old = &p.port;
        return done(&trf!("Zamiast portu {old}: sprawdź adres", "Instead of port {old}: check the address"), false);
    }
    done(if exists { tr!("Zostanie nadpisana", "Will be overwritten") } else { tr!("Zostanie utworzona", "Will be created") }, false)
}

fn refresh_restore() {
    let Some((list, cells, header)) = ui(|u| {
        let overwrite = conflict_choice(u.conflict) == 1;
        let l = u.loaded.as_ref()?;
        let m = &l.manifest;
        let name = l.path.file_name().unwrap_or_default().to_string_lossy();
        let header = format!("{name}  ·  {}  ·  {}  ·  {}", m.source.computer, m.source.os_name, m.created);
        Some((u.rlist, (0..l.rows.len()).map(|i| describe(l, i, overwrite)).collect::<Vec<_>>(), header))
    }) else {
        set_text(ui(|u| u.file), tr!("Nie wybrano pliku", "No file selected"));
        return update_count();
    };
    set_text(ui(|u| u.file), &header);
    for (i, (driver, port, status, bad)) in cells.iter().enumerate() {
        set_cell(list, i, 1, driver);
        set_cell(list, i, 2, port);
        set_cell(list, i, 3, &if *bad { format!("⚠ {status}") } else { status.clone() });
    }
    update_count();
    show_highlighted();
}

fn highlighted() -> Vec<usize> {
    let list = ui(|u| u.rlist);
    let mut v = Vec::new();
    let mut i = -1isize;
    loop {
        i = unsafe { SendMessageW(h(list), LVM_GETNEXTITEM, i as usize, LVNI_SELECTED as LPARAM) };
        if i < 0 {
            return v;
        }
        v.push(i as usize);
    }
}

/// Przepisuje port i sterownik podświetlonego wiersza do pól edycji.
fn show_highlighted() {
    let rows = highlighted();
    let (port, driver, apply, text, items, select) = ui(|u| {
        let mut items = vec![tr!("z kopii", "from the backup").to_string()];
        let (mut text, mut select) = (String::new(), None);
        if let Some(l) = &u.loaded {
            items.extend(l.target.driver_names());
            if let [i] = rows[..] {
                let r = &l.rows[i];
                text = r.port.clone().unwrap_or_else(|| l.manifest.printers[i].port.clone());
                select = Some(r.driver.as_ref().and_then(|d| items.iter().position(|x| x == d)).unwrap_or(0));
            }
        }
        (u.port, u.driver, u.apply, text, items, select)
    });
    fill_combo(driver, &items, select);
    set_text(port, &text);
    let busy = ui(|u| u.busy);
    for c in [port, driver, apply] {
        unsafe { EnableWindow(h(c), (!rows.is_empty() && !busy) as i32) };
    }
}

fn apply_choice(hwnd: HWND) {
    let rows = highlighted();
    let (port, driver) = ui(|u| (u.port, u.driver));
    let mut b = [0u16; 512];
    unsafe { GetWindowTextW(h(port), b.as_mut_ptr(), b.len() as i32) };
    let text = from_buf(&b).trim().to_string();
    let choice = unsafe { SendMessageW(h(driver), CB_GETCURSEL, 0, 0) };
    let error = ui(|u| {
        let l = u.loaded.as_mut()?;
        let names = l.target.driver_names();
        for i in rows {
            let original = &l.manifest.printers[i].port;
            let native = restore::proposed_port(&l.manifest.printers[i], &l.manifest, &l.target).1;
            // Puste pole przy wielu wierszach oznacza „bez zmian”.
            if !text.is_empty() {
                if text == *original && native {
                    l.rows[i].port = None;
                } else if let Err(e) = crate::ports::from_user_text(&text, &l.target.ports) {
                    return Some(e.text);
                } else {
                    l.rows[i].port = Some(text.clone());
                }
            }
            if choice >= 0 {
                l.rows[i].driver = names.get((choice as usize).wrapping_sub(1)).cloned();
            }
        }
        None
    });
    if let Some(e) = error {
        message(hwnd, &e, MB_ICONWARNING);
    }
    refresh_restore();
}

fn restore_selection() -> Vec<usize> {
    let (list, n) = ui(|u| (u.rlist, u.loaded.as_ref().map_or(0, |l| l.rows.len())));
    (0..n).filter(|i| is_checked(list, *i)).collect()
}

fn begin_restore(hwnd: HWND) {
    let rows = restore_selection();
    let on = |c: isize| unsafe { SendMessageW(h(c), BM_GETCHECK, 0, 0) } == BST_CHECKED as LRESULT;
    let (o, checks) = ui(|u| (conflict_choice(u.conflict) == 1, [u.shares, u.permissions, u.accounts, u.default_printer]));
    let opts = Options { overwrite: o, shares: on(checks[0]), permissions: on(checks[1]), accounts: on(checks[2]), default_printer: on(checks[3]) };
    let Some((path, jobs, unresolved, existing)) = ui(|u| {
        let l = u.loaded.as_ref()?;
        let name = |i: &usize| l.manifest.printers[*i].name.clone();
        let bad: Vec<String> = rows.iter().filter(|i| describe(l, **i, o).3).map(name).collect();
        let existing = if o { rows.iter().map(name).filter(|n| l.target.has_printer(n)).collect() } else { Vec::new() };
        let jobs: Vec<_> = rows.iter().map(|&i| restore::Job { index: i, port: l.rows[i].port.clone(), driver: l.rows[i].driver.clone() }).collect();
        Some((l.path.clone(), jobs, bad, existing))
    }) else {
        return;
    };
    if jobs.is_empty() {
        return;
    }
    let short = |v: &[String]| v.iter().take(12).cloned().collect::<Vec<_>>().join("\n") + if v.len() > 12 { "\n…" } else { "" };
    if !unresolved.is_empty() {
        let v = short(&unresolved);
        message(hwnd, &trf!("Te drukarki wymagają decyzji (znak ⚠ na liście). Uzupełnij je albo odznacz:\n\n{v}", "These printers need a decision (marked ⚠ in the list). Fix or clear them:\n\n{v}"), MB_ICONWARNING);
        return;
    }
    let n = jobs.len();
    let mut q = trf!("Przywrócić na tym komputerze drukarki: {n}?", "Restore {n} printers on this computer?");
    if !existing.is_empty() {
        let v = short(&existing);
        q += &trf!("\n\nZostaną nadpisane (obecny stan zapiszę obok pliku kopii):\n{v}", "\n\nThese will be overwritten (their current state is saved next to the backup file):\n{v}");
    }
    if message(hwnd, &q, MB_OKCANCEL | MB_ICONQUESTION) != IDOK {
        return;
    }
    spawn(hwnd, Job::Restore, move |sink| {
        restore::run(&path, &jobs, opts, hwnd_value(sink), sink).map(|r| {
            let (a, b, c, d) = (r.ok.len(), r.warned.len(), r.failed.len(), r.skipped.len());
            let mut t = trf!("Zgodne z kopią: {a}\nZ uwagami: {b}\nNieudane: {c}\nPominięte: {d}", "Matching the backup: {a}\nWith remarks: {b}\nFailed: {c}\nSkipped: {d}");
            for (title, v) in [(tr!("Nieudane", "Failed"), &r.failed), (tr!("Z uwagami (szczegóły w dzienniku)", "With remarks (details in the log)"), &r.warned)] {
                if !v.is_empty() {
                    t += &format!("\n\n{title}:\n{}", v.iter().take(12).cloned().collect::<Vec<_>>().join("\n"));
                }
            }
            t
        })
    });
}

fn hwnd_value(s: &WindowSink) -> isize {
    s.0
}

fn set_busy(busy: bool) {
    let c = ui(|u| {
        u.busy = busy;
        let mut v = vec![u.lang, u.admin, u.about];
        v.extend(u.page_controls().concat());
        v
    });
    for x in c {
        unsafe { EnableWindow(h(x), !busy as i32) };
    }
    update_count();
    if !busy {
        show_highlighted();
    }
}

fn start(hwnd: HWND, job: Job, names: Vec<String>, drivers: bool) {
    let j = job.clone();
    spawn(hwnd, job, move |sink| match &j {
        Job::Backup(p) => backup::create(&names, p, drivers, sink).map(|s| {
            let (saved, all, mb) = (s.saved, names.len(), s.size as f64 / 1048576.0);
            let mut t = trf!("Zapisano drukarki: {saved} z {all}. Rozmiar pliku: {mb:.1} MB.", "Printers saved: {saved} of {all}. File size: {mb:.1} MB.");
            for (title, v) in [(tr!("Nie zapisano", "Not saved"), &s.failed), (tr!("Bez plików sterownika", "Driver files missing"), &s.drivers_missing)] {
                if !v.is_empty() {
                    t += &format!("\n\n{title}:\n{}", v.join("\n"));
                }
            }
            t
        }),
        Job::Diag(p) => diag::write(p, sink).map(|n| trf!("Raport zapisany. Błędy odczytu: {n}.", "Report saved. Read errors: {n}.")),
        Job::Restore => unreachable!(),
    });
}

fn spawn(hwnd: HWND, job: Job, work: impl FnOnce(&WindowSink) -> Result<String> + Send + 'static) {
    set_busy(true);
    let target = hwnd as isize;
    std::thread::spawn(move || {
        // Biblioteki sterowników wywoływane przy odczycie ustawień mogą używać COM.
        unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        let sink = WindowSink(target);
        let r = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&sink))) {
            Ok(r) => r.map_err(|e| e.text),
            Err(_) => Err(tr!("Nieoczekiwany błąd programu.", "Unexpected program error.").to_string()),
        };
        sink.post(Event::Done(job, r));
        unsafe { CoUninitialize() };
    });
}

fn worker_event(hwnd: HWND, e: Event) {
    let bar = ui(|u| u.bar);
    match e {
        Event::Log(l, t) => append_log(l, &t),
        Event::Progress(done, total) => unsafe {
            SendMessageW(h(bar), PBM_SETRANGE32, 0, total as LPARAM);
            SendMessageW(h(bar), PBM_SETPOS, done, 0);
        },
        Event::Sizes(s) => {
            ui(|u| u.sizes = Some(s));
            show_size();
        }
        Event::Done(job, r) => {
            set_busy(false);
            unsafe { SendMessageW(h(bar), PBM_SETPOS, 0, 0) };
            let path = match job {
                Job::Backup(p) | Job::Diag(p) => p,
                Job::Restore => {
                    let (text, icon, level) = match r {
                        Ok(t) => (t, MB_ICONINFORMATION, Level::Info),
                        Err(t) => (t, MB_ICONERROR, Level::Error),
                    };
                    append_log(level, &text.replace("\n\n", " | ").replace('\n', ", "));
                    if let Ok(t) = Target::load() {
                        ui(|u| {
                            if let Some(l) = &mut u.loaded {
                                l.target = t;
                            }
                        });
                    }
                    refresh_restore();
                    reload(hwnd);
                    message(hwnd, &text, icon);
                    return;
                }
            };
            match r {
                Ok(t) => {
                    append_log(Level::Ok, &t.replace("\n\n", " ").replace('\n', " "));
                    let shown = path.display();
                    let q = trf!("{t}\n\n{shown}\n\nPokazać plik w folderze?", "{t}\n\n{shown}\n\nShow the file in its folder?");
                    if message(hwnd, &q, MB_YESNO | MB_ICONINFORMATION) == IDYES {
                        let (exe, arg) = (wide("explorer.exe"), wide(&format!("/select,\"{shown}\"")));
                        unsafe { ShellExecuteW(hwnd, null(), exe.as_ptr(), arg.as_ptr(), null(), SW_SHOWNORMAL) };
                    }
                }
                Err(t) => {
                    append_log(Level::Error, &t);
                    message(hwnd, &t, MB_ICONERROR);
                }
            }
        }
    }
}
