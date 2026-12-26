<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/releases">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/img/baner-ciemny-pl.webp">
      <img src=".github/img/baner-jasny-pl.webp" alt="PrintersBackup - wszystkie drukarki na nowym komputerze, z jednego pliku" width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/actions/workflows/sprawdzanie.yml"><img src="https://github.com/external-user-84/PrintersBackup/actions/workflows/sprawdzanie.yml/badge.svg" alt="Sprawdzanie kodu"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/github/v/tag/external-user-84/PrintersBackup?label=wersja&color=0063b1" alt="Najnowsza wersja"></a>
  <img src="https://img.shields.io/badge/Windows-10_%7C_11-0078d4" alt="Windows 10, 11">
  <img src="https://img.shields.io/badge/Windows_Server-2016%2B-0078d4" alt="Windows Server 2016+">
  <img src="https://img.shields.io/badge/Rust-2024-b7410e?logo=rust&logoColor=white" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licencja-GPL--2.0--or--later-5f5356" alt="Licencja GPL-2.0 lub nowsza"></a>
</p>

<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/releases/download/v0.2.0/PrintersBackup.exe"><b>Pobierz program</b></a> &nbsp;|&nbsp;
  <a href="#przenoszenie-krok-po-kroku"><b>Jak używać</b></a> &nbsp;|&nbsp;
  <a href="#ograniczenia"><b>Ograniczenia</b></a> &nbsp;|&nbsp;
  <a href="README.en.md"><b>In English</b></a>
</p>

# PrintersBackup

**PrintersBackup** zapisuje drukarki z komputera z Windows do jednego pliku i odtwarza je na innym: z tymi samymi nazwami,
sterownikami, portami, ustawieniami i uprawnieniami. To jeden plik `.exe`, bez instalacji. Działa na Windows 10 i 11, a także
na systemach serwerowych od Windows Server 2016.

Program powstał z potrzeby chwili: drukarki trzeba było przenieść, a przepisywanie wszystkiego ręcznie nie wchodziło w grę.

> [!NOTE]
> To wersja testowa. Zanim użyjesz jej na ważnym komputerze, wypróbuj przywracanie na maszynie wirtualnej.

## Jak to wygląda

| Kopia zapasowa | Przywracanie |
|:---:|:---:|
| ![Lista drukarek do zapisania, pod nią przewidywany rozmiar pliku](.github/img/kopia-pl.webp) | ![Lista drukarek z kopii z portem docelowym i opisem, co się stanie](.github/img/przywracanie-pl.webp) |

<p align="center"><sub>Zrzuty pokazują dane przykładowe.</sub></p>

## Co trafia do kopii

- **Drukarki:** nazwa, udział, lokalizacja, komentarz, priorytet, godziny dostępności, opcje kolejki.
- **Ustawienia wydruku** razem z prywatnymi danymi sterownika i jego konfiguracją.
- **Porty TCP/IP:** adres, RAW lub LPR, numer portu, kolejka, SNMP.
- **Pakiety sterowników** z magazynu Windows, także 32-bitowe, jeśli są zainstalowane.
- **Uprawnienia** do drukarek i własne rozmiary papieru.
- **Ustawienia kont** zalogowanych w chwili tworzenia kopii, także kont usług.

## Co pomaga przy przenoszeniu

- przewidywany rozmiar pliku i ostrzeżenie, gdy na dysku zabraknie miejsca,
- podgląd przed przywróceniem: przy każdej drukarce widać, co się stanie i co wymaga decyzji,
- zmiana portu, adresu IP albo sterownika dla wybranych drukarek,
- kopia obecnego stanu przed nadpisaniem istniejących drukarek,
- odczyt każdej drukarki po przywróceniu i lista różnic względem kopii,
- raport diagnostyczny do pliku tekstowego, który niczego w systemie nie zmienia,
- interfejs po polsku i angielsku.

## Przenoszenie krok po kroku

1. Pobierz **[PrintersBackup.exe](https://github.com/external-user-84/PrintersBackup/releases/download/v0.2.0/PrintersBackup.exe)**. Wszystkie wersje są w [Releases](https://github.com/external-user-84/PrintersBackup/releases), pliki pod
   rozwijaną listą **Assets**.
2. Na starym komputerze uruchom program jako administrator, zaznacz drukarki i wybierz **Utwórz kopię**. Jeśli drukuje
   usługa, zrób to, gdy ona działa.
3. Skopiuj program i plik `.pbak` na nowy komputer. Uruchom program jako administrator i w zakładce **Przywracanie**
   wybierz plik.
4. Przejrzyj kolumnę **Co się stanie**. Dla podświetlonych drukarek możesz wpisać inny adres IP lub port albo wybrać inny
   sterownik.
5. Przywróć najpierw jedną drukarkę i wydrukuj próbę. Potem przywróć resztę.

Windows może zapytać o zaufanie do wydawcy sterownika, np. Seagull albo Phoenix Contact. Bez zgody drukarki z tym
sterownikiem nie wrócą.

> [!IMPORTANT]
> Plik `.pbak` **nie jest szyfrowany**. Zawiera adresy, nazwy kont i community SNMP, więc przechowuj go jak dane
> administracyjne i nie dołączaj do publicznych zgłoszeń.

**Wymagania:** 64-bitowy Windows 10, 11 albo Windows Server 2016 lub nowszy. Do przywracania potrzebne są uprawnienia
administratora.

## Ograniczenia

- Porty WSD i porty programów producentów (np. ZDesigner Port Monitor) trzeba zastąpić portem TCP/IP. Program podpowiada
  adres, jeśli uda się go ustalić.
- Drukarki programów takich jak PDFCreator instaluje się razem z tymi programami.
- Sterowniki Seagull mogą trzymać część ustawień poza buforem wydruku. Tych ustawień kopia nie obejmuje.
- Ustawienia konta wracają tylko wtedy, gdy to konto jest zalogowane albo działa jego usługa.
- Drukarki nie są publikowane w Active Directory.
- Program nie jest podpisany cyfrowo. SmartScreen może ostrzec przed uruchomieniem, a Smart App Control w Windows 11 może
  go zablokować.

<details>
<summary><b>Budowa pliku .pbak</b></summary>

<br>

To zwykły ZIP. `manifest.json` opisuje drukarki, porty, sterowniki i uprawnienia, a katalog `drivers` zawiera pakiety
sterowników. Każdy plik ma sumę SHA-256, sprawdzaną zaraz po zapisie i przed instalacją.

</details>

## Budowanie ze źródeł

Potrzebne: [Rust](https://rustup.rs/) i narzędzia kompilacji C++ z Visual Studio.

```powershell
git clone https://github.com/external-user-84/PrintersBackup.git
cd PrintersBackup
cargo build --release
```

Program pojawi się w `target/release/PrintersBackup.exe`.

<details>
<summary><b>Testy</b></summary>

<br>

| Polecenie | Co robi |
|---|---|
| `cargo test` | testy jednostkowe |
| `cargo test --test live_backup -- --ignored --nocapture` | kopia i raport z prawdziwych drukarek tego komputera, bez zmian w systemie |
| `cargo run --features demo` | okno z danymi przykładowymi, takimi jak na zrzutach |

</details>

## Pomoc i współpraca

[Załóż zgłoszenie](https://github.com/external-user-84/PrintersBackup/issues/new/choose), jeśli coś nie działa albo czegoś brakuje. Najbardziej przydają się wyniki
z innych drukarek i wersji Windows. Zanim dołączysz dziennik lub raport, usuń z niego nazwy, adresy i konta.

Historia wersji: [CHANGELOG.md](CHANGELOG.md).

## Licencja

[GPL-2.0-or-later](LICENSE), © Jakub Górny. Program działa bez gwarancji. Nazwy producentów i modeli drukarek należą do ich
właścicieli, a projekt nie jest z nimi związany.
