//! Dwa języki interfejsu. Teksty stoją obok siebie w miejscu użycia: `tr!("polski", "english")`.
use std::sync::atomic::{AtomicU8, Ordering};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Pl,
    En,
}

static LANG: AtomicU8 = AtomicU8::new(1);

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == 0 { Lang::Pl } else { Lang::En }
}

pub fn set_lang(l: Lang) {
    LANG.store(if l == Lang::Pl { 0 } else { 1 }, Ordering::Relaxed);
}

/// Ustawia język według języka interfejsu Windows (0x15 = polski).
pub fn detect() {
    let id = unsafe { GetUserDefaultUILanguage() };
    set_lang(if id & 0x3ff == 0x15 { Lang::Pl } else { Lang::En });
}

#[macro_export]
macro_rules! tr {
    ($pl:expr, $en:expr) => {
        if $crate::i18n::lang() == $crate::i18n::Lang::Pl { $pl } else { $en }
    };
}

/// Jak `tr!`, ale z formatowaniem (zmienne podaje się w treści: `{nazwa}`).
#[macro_export]
macro_rules! trf {
    ($pl:literal, $en:literal) => {
        if $crate::i18n::lang() == $crate::i18n::Lang::Pl { format!($pl) } else { format!($en) }
    };
}
