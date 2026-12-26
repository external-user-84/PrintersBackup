//! Ocena, czy pakiet sterownika (INF) przewiduje dany system Windows.
use crate::model::SystemInfo;

pub fn decode_text(b: &[u8]) -> String {
    match b {
        [0xff, 0xfe, r @ ..] => String::from_utf16_lossy(&r.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xfe, 0xff, r @ ..] => String::from_utf16_lossy(&r.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xef, 0xbb, 0xbf, r @ ..] => String::from_utf8_lossy(r).into_owned(),
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}

/// Dopiski systemów z sekcji [Manufacturer], np. `["NTamd64", "NTamd64.10.0"]`.
pub fn inf_targets(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.starts_with('[') {
            inside = line.trim_matches(['[', ']', ' ']).eq_ignore_ascii_case("manufacturer");
        } else if inside && !line.is_empty() {
            let value = after_equals(line);
            for t in value.split(',').skip(1).map(str::trim).filter(|t| !t.is_empty()) {
                if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
                    out.push(t.to_string());
                }
            }
        }
    }
    out
}

fn strip_comment(l: &str) -> &str {
    let mut quoted = false;
    for (i, c) in l.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => return &l[..i],
            _ => {}
        }
    }
    l
}

fn after_equals(l: &str) -> &str {
    let mut quoted = false;
    for (i, c) in l.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '=' if !quoted => return &l[i + 1..],
            _ => {}
        }
    }
    l
}

/// Składnia: `NT[arch][.major[.minor[.typ_produktu[.zestaw[.kompilacja]]]]]`.
fn target_matches(t: &str, arch: &str, os: &SystemInfo) -> bool {
    let low = t.to_ascii_lowercase();
    let mut parts = low.split('.');
    let head = parts.next().unwrap_or("");
    if head != "nt" && head != format!("nt{arch}") {
        return false;
    }
    let rest: Vec<Option<u32>> = parts
        .map(|p| match p.strip_prefix("0x") {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => p.parse().ok(),
        })
        .collect();
    let n = |i: usize| rest.get(i).copied().flatten();
    let need = (n(0).unwrap_or(0), n(1).unwrap_or(0), n(4).unwrap_or(0));
    n(2).is_none_or(|p| p == os.product_type) && (os.major, os.minor, os.build) >= need
}

/// Pusta lista (nieodczytany INF) nie blokuje próby instalacji.
pub fn supports(targets: &[String], os: &SystemInfo) -> bool {
    let arch = if os.environment == "Windows ARM64" { "arm64" } else { "amd64" };
    targets.is_empty() || targets.iter().any(|t| target_matches(t, arch, os))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(build: u32, product_type: u32) -> SystemInfo {
        SystemInfo { major: 10, minor: 0, build, product_type, environment: "Windows x64".into(), ..Default::default() }
    }
    fn t(s: &str) -> Vec<String> {
        inf_targets(&format!("[Version]\nx=y\n[Manufacturer]\n{s}\n[Models]\n\"A,B\"=C,NTarm64\n"))
    }

    #[test]
    fn parses_manufacturer_section() {
        assert_eq!(t("%EPSON% = EPSON,NTarm64,NTamd64.5.2, NTamd64.10.0 ; komentarz, NTx86"), ["NTarm64", "NTamd64.5.2", "NTamd64.10.0"]);
        assert_eq!(t("\"a=b;c\"=PRINTERS, NTamd64"), ["NTamd64"]);
    }

    #[test]
    fn matches_like_windows() {
        let (s2016, s2025, w11) = (os(14393, 3), os(26100, 3), os(26100, 1));
        assert!(supports(&t("a=b,NTamd64.6.0"), &s2025));
        assert!(supports(&t("a=b,NTamd64.10.0...14393"), &s2016));
        assert!(!supports(&t("a=b,NTamd64.10.0...22000"), &s2016));
        assert!(supports(&t("a=b,NTamd64.10.0...22000"), &s2025));
        assert!(!supports(&t("a=b,NTx86,NTarm64"), &s2025));
        assert!(supports(&t("a=b,NTamd64.10.0.1"), &w11));
        assert!(!supports(&t("a=b,NTamd64.10.0.1"), &s2025));
        assert!(supports(&[], &s2025));
    }
}
