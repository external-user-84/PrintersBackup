//! Porty drukarek: odczyt konfiguracji i tworzenie na nowym komputerze.
use crate::model::*;
use crate::spooler::{self, PrinterHandle};
use crate::winutil::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Printing::*;

const TCP_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Print\Monitors\Standard TCP/IP Port\Ports";

/// Wszystkie porty komputera; dla standardowych portów TCP/IP razem z adresem, kolejką i SNMP.
pub fn all() -> Result<Vec<Port>> {
    Ok(spooler::ports()?
        .into_iter()
        .map(|(name, monitor, description)| {
            let tcp = read_tcp(&name);
            let suggested_host = if tcp.is_none() { suggest_host(&name) } else { String::new() };
            Port { tcp, name, monitor, description, suggested_host }
        })
        .collect())
}

pub const MONITORS_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Print\Monitors";

/// Adres drukarki kryjący się za portem WSD albo portem producenta (np. „ZDesigner Port Monitor”).
fn suggest_host(name: &str) -> String {
    let wsd = format!("{MONITORS_KEY}\\WSD Port\\Ports\\{name}");
    if let Some(uuid) = reg_string(&wsd, "Printer UUID") {
        let dev = format!(r"SYSTEM\CurrentControlSet\Enum\SWD\DAFWSDProvider\urn:uuid:{uuid}");
        if let Some(h) = reg_string(&dev, "LocationInformation").as_deref().and_then(find_ipv4) {
            return h;
        }
    }
    // Monitory producentów trzymają port w podkluczu o jego nazwie, a adres w wartości tekstowej.
    let skip = ["Local Port", "Standard TCP/IP Port", "USB Monitor", "Appmon", "Virtual Port Monitor"];
    for m in reg_subkeys(MONITORS_KEY).iter().filter(|m| !skip.contains(&m.as_str())) {
        if let Some(h) = search_key(&format!("{MONITORS_KEY}\\{m}"), name, 0) {
            return h;
        }
    }
    find_ipv4(name).unwrap_or_default()
}

fn search_key(path: &str, port: &str, depth: u32) -> Option<String> {
    for k in reg_subkeys(path) {
        let sub = format!("{path}\\{k}");
        let hit = if k.eq_ignore_ascii_case(port) { any_address(&sub, 0) } else if depth < 2 { search_key(&sub, port, depth + 1) } else { None };
        if hit.is_some() {
            return hit;
        }
    }
    None
}

fn any_address(path: &str, depth: u32) -> Option<String> {
    let own = reg_values(path).iter().filter(|(_, t, _)| *t == 1 || *t == 2).find_map(|(_, _, d)| find_ipv4(&reg_text(d)));
    own.or_else(|| if depth < 2 { reg_subkeys(path).iter().find_map(|k| any_address(&format!("{path}\\{k}"), depth + 1)) } else { None })
}

/// Pierwszy adres IPv4 w tekście, np. w `LAN_192.0.2.67` albo `http://10.0.0.5:80/WSD`.
pub fn find_ipv4(s: &str) -> Option<String> {
    s.split(|c: char| !c.is_ascii_digit() && c != '.')
        .find_map(|t| t.parse::<std::net::Ipv4Addr>().ok())
        .filter(|a| a.octets()[0] != 0 && a.octets()[3] != 0 && !a.is_loopback() && !a.is_broadcast())
        .map(|a| a.to_string())
}

pub fn read_tcp(name: &str) -> Option<TcpPort> {
    // Nazwa portu z „\” nie jest poprawnym kluczem TCP/IP, a zmieniłaby ścieżkę w rejestrze.
    if name.is_empty() || name.contains('\\') {
        return None;
    }
    let k = format!("{TCP_KEY}\\{name}");
    let protocol = reg_dword(&k, "Protocol")?;
    let s = |n| reg_string(&k, n).unwrap_or_default();
    let d = |n| reg_dword(&k, n).unwrap_or(0);
    let host = Some(s("HostName")).filter(|h| !h.is_empty()).unwrap_or_else(|| s("IPAddress"));
    Some(TcpPort {
        host,
        protocol,
        port_number: d("PortNumber"),
        queue: s("Queue"),
        double_spool: d("Double Spool") != 0,
        snmp_enabled: d("SNMP Enabled") != 0,
        snmp_community: s("SNMP Community"),
        snmp_index: d("SNMP Index"),
        mib_index: d("PortMonMibPortIndex"),
    })
}

fn put(dst: &mut [u16], s: &str, what: &str) -> Result<()> {
    let w = wide(s);
    if w.len() > dst.len() {
        return Err(Error::msg(crate::trf!("Zbyt długa wartość ({what}): {s}", "Value too long ({what}): {s}")));
    }
    dst[..w.len()].copy_from_slice(&w);
    Ok(())
}

pub fn port_data(name: &str, t: &TcpPort) -> Result<PORT_DATA_2> {
    let mut d: PORT_DATA_2 = unsafe { std::mem::zeroed() };
    put(&mut d.sztPortName, name, "port")?;
    put(&mut d.sztHostAddress, &t.host, "host")?;
    put(&mut d.sztSNMPCommunity, &t.snmp_community, "SNMP")?;
    put(&mut d.sztQueue, &t.queue, "LPR")?;
    d.dwVersion = 2;
    d.dwProtocol = t.protocol;
    d.cbSize = size_of::<PORT_DATA_2>() as u32;
    d.dwDoubleSpool = t.double_spool as u32;
    d.dwPortNumber = t.port_number;
    d.dwSNMPEnabled = t.snmp_enabled as u32;
    d.dwSNMPDevIndex = t.snmp_index;
    d.dwPortMonitorMibIndex = t.mib_index;
    Ok(d)
}

fn xcv(monitor: &str, command: &str, input: &[u8]) -> Result<()> {
    let h = PrinterHandle::open(Some(&format!(",XcvMonitor {monitor}")), SERVER_ACCESS_ADMINISTER)?;
    let c = wide(command);
    let (mut need, mut status) = (0u32, 0u32);
    let mut out = [0u64; 8];
    let ok = unsafe { XcvDataW(h.0.Value as HANDLE, c.as_ptr(), input.as_ptr(), input.len() as u32, out.as_mut_ptr().cast(), 64, &mut need, &mut status) };
    if ok == 0 {
        return Err(Error::last());
    }
    if status == 0 { Ok(()) } else { Err(Error::win(status)) }
}

pub fn add_tcp(name: &str, t: &TcpPort) -> Result<()> {
    let d = port_data(name, t)?;
    let bytes = unsafe { std::slice::from_raw_parts((&raw const d).cast::<u8>(), size_of::<PORT_DATA_2>()) };
    xcv("Standard TCP/IP Port", "AddPort", bytes)
}

pub fn add_local(name: &str) -> Result<()> {
    let w = wide(name);
    let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr().cast::<u8>(), w.len() * 2) };
    xcv("Local Port", "AddPort", bytes)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Port już istnieje i pasuje.
    Use(String),
    CreateTcp(String, TcpPort),
    CreateLocal(String),
    /// Portu nie da się odtworzyć programowo (USB, WSD, monitor producenta).
    NeedsChoice,
}

fn same_target(a: &TcpPort, b: &TcpPort) -> bool {
    a.host.eq_ignore_ascii_case(&b.host) && a.protocol == b.protocol && a.port_number == b.port_number && a.queue == b.queue
}

/// Decyduje, jak uzyskać port z kopii na tym komputerze.
pub fn resolve(p: &Port, existing: &[Port]) -> Resolution {
    let find = |n: &str| existing.iter().find(|e| e.name.eq_ignore_ascii_case(n));
    if let Some(t) = &p.tcp {
        let mut name = p.name.clone();
        let mut i = 2;
        // Ta sama nazwa, ale inny adres: nie przepinamy cudzego portu, tworzymy obok nowy.
        while let Some(e) = find(&name) {
            if e.tcp.as_ref().is_some_and(|x| same_target(x, t)) {
                return Resolution::Use(e.name.clone());
            }
            name = format!("{}_{i}", p.name);
            i += 1;
        }
        return Resolution::CreateTcp(name, t.clone());
    }
    if let Some(e) = find(&p.name) {
        return Resolution::Use(e.name.clone());
    }
    let is_usb = p.name.to_ascii_uppercase().starts_with("USB") || p.name.to_ascii_uppercase().starts_with("DOT4");
    if p.monitor.eq_ignore_ascii_case("Local Port") || p.monitor.eq_ignore_ascii_case("Local Monitor") {
        if !is_usb && !p.name.is_empty() {
            return Resolution::CreateLocal(p.name.clone());
        }
    }
    Resolution::NeedsChoice
}

/// Tekst wpisany w polu „Port docelowy”: istniejący port, nazwa LPT/COM/FILE albo adres drukarki.
pub fn from_user_text(text: &str, existing: &[Port]) -> Result<Resolution> {
    let t = text.trim();
    if let Some(e) = existing.iter().find(|e| e.name.eq_ignore_ascii_case(t)) {
        return Ok(Resolution::Use(e.name.clone()));
    }
    let host = t.strip_prefix("IP_").unwrap_or(t);
    let (host, port_number) = match host.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => match p.parse::<u16>() {
            Ok(n) if n > 0 => (h, n as u32),
            _ => return Err(Error::msg(crate::trf!("Niepoprawny numer portu: {t}", "Invalid port number: {t}"))),
        },
        _ => (host, 9100),
    };
    let valid = !host.is_empty() && host.len() < 128 && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c));
    if !valid {
        return Err(Error::msg(crate::trf!(
            "„{t}” nie jest istniejącym portem ani adresem drukarki.",
            "\"{t}\" is neither an existing port nor a printer address."
        )));
    }
    let tcp = TcpPort { host: host.into(), protocol: 1, port_number, snmp_community: "public".into(), snmp_index: 1, ..Default::default() };
    let name = if port_number == 9100 { format!("IP_{host}") } else { format!("IP_{host}_{port_number}") };
    Ok(resolve(&Port { name, monitor: "Standard TCP/IP Port".into(), tcp: Some(tcp), ..Default::default() }, existing))
}

pub fn create(r: &Resolution) -> Result<String> {
    match r {
        Resolution::Use(n) => Ok(n.clone()),
        Resolution::CreateTcp(n, t) => add_tcp(n, t).map(|_| n.clone()),
        Resolution::CreateLocal(n) => add_local(n).map(|_| n.clone()),
        Resolution::NeedsChoice => Err(Error::msg(crate::tr!("nie wskazano portu", "no port selected"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp(name: &str, host: &str) -> Port {
        Port { name: name.into(), monitor: "Standard TCP/IP Port".into(), tcp: Some(TcpPort { host: host.into(), protocol: 1, port_number: 9100, ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn tcp_port_is_created_reused_or_renamed() {
        let p = tcp("ZEBRA01", "10.0.0.5");
        assert!(matches!(resolve(&p, &[]), Resolution::CreateTcp(n, _) if n == "ZEBRA01"));
        assert_eq!(resolve(&p, &[tcp("zebra01", "10.0.0.5")]), Resolution::Use("zebra01".into()));
        assert!(matches!(resolve(&p, &[tcp("ZEBRA01", "10.0.0.6")]), Resolution::CreateTcp(n, _) if n == "ZEBRA01_2"));
    }

    #[test]
    fn usb_and_wsd_need_a_choice() {
        for (n, m) in [("USB001", "Local Monitor"), ("WSD-1234", "WSD Port Monitor")] {
            assert_eq!(resolve(&Port { name: n.into(), monitor: m.into(), ..Default::default() }, &[]), Resolution::NeedsChoice);
        }
    }

    #[test]
    fn address_is_found_in_text() {
        assert_eq!(find_ipv4("LAN_192.0.2.67").as_deref(), Some("192.0.2.67"));
        assert_eq!(find_ipv4("http://192.0.2.40:80/WSD/DEVICE").as_deref(), Some("192.0.2.40"));
        for s in ["LAN_20-45", "LAN_zq620_2", "0.0.0.0", "1.0.0.0", "1.2.3"] {
            assert_eq!(find_ipv4(s), None, "{s}");
        }
    }

    #[test]
    fn user_text() {
        assert!(matches!(from_user_text("192.0.2.50", &[]).unwrap(), Resolution::CreateTcp(n, t) if n == "IP_192.0.2.50" && t.port_number == 9100));
        assert!(matches!(from_user_text("zebra-7:6101", &[]).unwrap(), Resolution::CreateTcp(_, t) if t.host == "zebra-7" && t.port_number == 6101));
        assert!(from_user_text("to nie port!", &[]).is_err());
        assert!(from_user_text("host:abc", &[]).is_err());
    }

    #[test]
    fn port_data_layout() {
        let d = port_data("P", &TcpPort { host: "h".into(), protocol: 2, port_number: 515, queue: "q".into(), ..Default::default() }).unwrap();
        assert_eq!(d.cbSize as usize, size_of::<PORT_DATA_2>());
        assert!(port_data(&"x".repeat(64), &TcpPort::default()).is_err());
    }
}
