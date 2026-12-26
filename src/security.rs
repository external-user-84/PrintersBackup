//! Uprawnienia do drukarek: odczyt listy ACL i odtworzenie jej na innym komputerze.
use crate::model::Ace;
use crate::winutil::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;

/// # Safety
/// `sid` musi wskazywać poprawny SID.
pub unsafe fn sid_to_string(sid: PSID) -> Option<String> {
    unsafe {
        let mut p = null_mut();
        if ConvertSidToStringSidW(sid, &mut p) == 0 {
            return None;
        }
        let s = from_pwstr(p);
        LocalFree(p.cast());
        Some(s)
    }
}

/// SID konta o podanej nazwie (użytkownik, grupa albo komputer).
pub fn account_sid(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let n = wide(name);
    let mut sid = [0u64; 16];
    let mut dom = [0u16; 512];
    let (mut cs, mut cd, mut kind) = (size_of_val(&sid) as u32, dom.len() as u32, 0);
    unsafe {
        let p = sid.as_mut_ptr().cast();
        if LookupAccountNameW(null(), n.as_ptr(), p, &mut cs, dom.as_mut_ptr(), &mut cd, &mut kind) == 0 {
            return None;
        }
        sid_to_string(p)
    }
}

/// Nazwa konta dla SID-u zapisanego tekstem; pusta, gdy nieznane.
pub fn name_of(sid: &str) -> String {
    let w = wide(sid);
    let mut p = null_mut();
    unsafe {
        if ConvertStringSidToSidW(w.as_ptr(), &mut p) == 0 {
            return String::new();
        }
        let n = account_name(p);
        LocalFree(p.cast());
        n
    }
}

unsafe fn account_name(sid: PSID) -> String {
    let (mut name, mut dom) = ([0u16; 512], [0u16; 512]);
    let (mut cn, mut cd, mut kind) = (512, 512, 0);
    let ok = unsafe { LookupAccountSidW(null(), sid, name.as_mut_ptr(), &mut cn, dom.as_mut_ptr(), &mut cd, &mut kind) };
    if ok == 0 {
        return String::new();
    }
    let (n, d) = (from_buf(&name), from_buf(&dom));
    if d.is_empty() { n } else { format!("{d}\\{n}") }
}

/// Odczytuje wpisy DACL. Drugi element: liczba wpisów nietypowych, których nie przenosimy.
///
/// # Safety
/// `sd` musi wskazywać poprawny deskryptor zabezpieczeń.
pub unsafe fn read_dacl(sd: PSECURITY_DESCRIPTOR) -> Option<(Vec<Ace>, usize)> {
    unsafe {
        let (mut present, mut defaulted, mut acl) = (0, 0, null_mut::<ACL>());
        if sd.is_null() || GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) == 0 || present == 0 || acl.is_null() {
            return None;
        }
        let (mut out, mut skipped) = (Vec::new(), 0);
        for i in 0..(*acl).AceCount as u32 {
            let mut p = null_mut();
            if GetAce(acl, i, &mut p) == 0 {
                continue;
            }
            let h = &*(p as *const ACE_HEADER);
            // 0 = ACCESS_ALLOWED_ACE, 1 = ACCESS_DENIED_ACE (ten sam układ pól)
            if h.AceType > 1 {
                skipped += 1;
                continue;
            }
            let a = p as *const ACCESS_ALLOWED_ACE;
            let sid = (&raw const (*a).SidStart) as PSID;
            let Some(text) = sid_to_string(sid) else {
                skipped += 1;
                continue;
            };
            out.push(Ace { allow: h.AceType == 0, flags: h.AceFlags, mask: (*a).Mask, account: account_name(sid), sid: text });
        }
        Some((out, skipped))
    }
}

/// Dopasowuje wpisy do nowego komputera. Konta domenowe i wbudowane mają te same SID-y wszędzie;
/// konta lokalne starego komputera szukamy po nazwie, a nieodnalezione pomijamy.
pub fn remap(aces: &[Ace], source_sid: &str, target_sid: &str, find: impl Fn(&str) -> Option<String>) -> (Vec<Ace>, Vec<String>) {
    let mut lost = Vec::new();
    let prefix = format!("{source_sid}-");
    let out = aces
        .iter()
        .filter_map(|a| {
            if source_sid.is_empty() || source_sid == target_sid || !a.sid.starts_with(&prefix) {
                return Some(a.clone());
            }
            let short = a.account.rsplit('\\').next().unwrap_or("");
            match find(short) {
                Some(sid) if !short.is_empty() => Some(Ace { sid, ..a.clone() }),
                _ => {
                    lost.push(if a.account.is_empty() { a.sid.clone() } else { a.account.clone() });
                    None
                }
            }
        })
        .collect();
    (out, lost)
}

pub fn to_sddl(aces: &[Ace]) -> String {
    let mut s = String::from("D:");
    for a in aces {
        let flags: String = [(1, "OI"), (2, "CI"), (4, "NP"), (8, "IO"), (0x10, "ID")]
            .iter()
            .filter(|(b, _)| a.flags & b != 0)
            .map(|(_, t)| *t)
            .collect();
        s += &format!("({};{flags};0x{:x};;;{})", if a.allow { "A" } else { "D" }, a.mask, a.sid);
    }
    s
}

/// Deskryptor zabezpieczeń zbudowany z SDDL; zwalniany automatycznie.
pub struct Descriptor(pub PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn from_sddl(sddl: &str) -> Result<Self> {
        let w = wide(sddl);
        let mut sd = null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), 1, &mut sd, null_mut()) } == 0 {
            return Err(Error::last());
        }
        Ok(Descriptor(sd))
    }
}
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0.cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ace(sid: &str, account: &str) -> Ace {
        Ace { allow: true, flags: 0x09, mask: 0xf000c, sid: sid.into(), account: account.into() }
    }

    #[test]
    fn local_accounts_are_remapped_and_domain_kept() {
        let src = "S-1-5-21-1-2-3";
        let aces = [ace("S-1-5-21-1-2-3-1001", "OLD\\magazyn"), ace("S-1-5-21-9-9-9-512", "FIRMA\\Drukarki"), ace("S-1-5-21-1-2-3-1002", "OLD\\nikt"), ace("S-1-1-0", "Wszyscy")];
        let (out, lost) = remap(&aces, src, "S-1-5-21-7-7-7", |n| (n == "magazyn").then(|| "S-1-5-21-7-7-7-1500".to_string()));
        assert_eq!(out.iter().map(|a| a.sid.as_str()).collect::<Vec<_>>(), ["S-1-5-21-7-7-7-1500", "S-1-5-21-9-9-9-512", "S-1-1-0"]);
        assert_eq!(lost, ["OLD\\nikt"]);
    }

    #[test]
    fn sddl_roundtrip_through_windows() {
        let aces = [ace("S-1-5-32-544", ""), Ace { allow: false, flags: 0, mask: 0x20008, sid: "S-1-1-0".into(), account: String::new() }];
        let sd = Descriptor::from_sddl(&to_sddl(&aces)).unwrap();
        let (back, skipped) = unsafe { read_dacl(sd.0) }.unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(back.len(), 2);
        for (a, b) in aces.iter().zip(&back) {
            assert_eq!((a.allow, a.flags, a.mask, &a.sid), (b.allow, b.flags, b.mask, &b.sid));
        }
    }
}
