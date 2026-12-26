<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/releases">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/img/baner-ciemny-en.webp">
      <img src=".github/img/baner-jasny-en.webp" alt="PrintersBackup - every printer on the new computer, from a single file" width="100%">
    </picture>
  </a>
</p>

<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/actions/workflows/sprawdzanie.yml"><img src="https://github.com/external-user-84/PrintersBackup/actions/workflows/sprawdzanie.yml/badge.svg" alt="Code checks"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/github/v/tag/external-user-84/PrintersBackup?label=version&color=0063b1" alt="Latest version"></a>
  <img src="https://img.shields.io/badge/Windows-10_%7C_11-0078d4" alt="Windows 10, 11">
  <img src="https://img.shields.io/badge/Windows_Server-2016%2B-0078d4" alt="Windows Server 2016+">
  <img src="https://img.shields.io/badge/Rust-2024-b7410e?logo=rust&logoColor=white" alt="Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--2.0--or--later-5f5356" alt="GPL-2.0 or later"></a>
</p>

<p align="center">
  <a href="https://github.com/external-user-84/PrintersBackup/releases/download/v0.2.0/PrintersBackup.exe"><b>Download</b></a> &nbsp;|&nbsp;
  <a href="#moving-printers-step-by-step"><b>How to use it</b></a> &nbsp;|&nbsp;
  <a href="#limitations"><b>Limitations</b></a> &nbsp;|&nbsp;
  <a href="README.md"><b>Po polsku</b></a>
</p>

# PrintersBackup

**PrintersBackup** saves the printers of a Windows computer to a single file and recreates them on another one, with the same
names, drivers, ports, settings and permissions. It is one `.exe` file and needs no installation. It runs on Windows 10 and
11, and on server systems from Windows Server 2016.

The program was born out of necessity: printers had to be moved, and re-entering everything by hand was not an option.

> [!NOTE]
> This is a test release. Before using it on an important computer, try restoring on a virtual machine.

## What it looks like

| Backup | Restore |
|:---:|:---:|
| ![List of printers to save, with the expected file size below](.github/img/kopia-en.webp) | ![List of printers in the backup with the target port and what will happen](.github/img/przywracanie-en.webp) |

<p align="center"><sub>The screenshots show sample data.</sub></p>

## What is saved

- **Printers:** name, share, location, comment, priority, available hours, queue options.
- **Print settings,** including the driver's private data and configuration.
- **TCP/IP ports:** address, RAW or LPR, port number, queue, SNMP.
- **Driver packages** from the Windows driver store, including 32-bit ones if they are installed.
- **Permissions** and custom paper sizes.
- **Settings of accounts** that are signed in when the backup is made, including service accounts.

## What helps with the move

- expected file size and a warning when the drive is too full,
- a preview before restoring: for each printer you see what will happen and what needs a decision,
- a different port, IP address or driver for selected printers,
- a backup of the current state before existing printers are overwritten,
- every restored printer is read back and differences from the backup are listed,
- a diagnostic report in a text file that changes nothing on the system,
- interface in English and Polish.

## Moving printers step by step

1. Download **[PrintersBackup.exe](https://github.com/external-user-84/PrintersBackup/releases/download/v0.2.0/PrintersBackup.exe)**. All versions are in [Releases](https://github.com/external-user-84/PrintersBackup/releases), with the files
   under the collapsible **Assets** list.
2. On the old computer, run it as administrator, select the printers and choose **Create backup**. If a service does the
   printing, do this while it is running.
3. Copy the program and the `.pbak` file to the new computer. Run the program as administrator and open the file on the
   **Restore** tab.
4. Check the **What will happen** column. For highlighted printers you can enter another IP address or port, or pick another
   driver.
5. Restore one printer first and print a test page. Then restore the rest.

Windows may ask whether you trust the driver's publisher, for example Seagull or Phoenix Contact. If you decline, printers that use
that driver will not be restored.

> [!IMPORTANT]
> The `.pbak` file is **not encrypted**. It contains addresses, account names and SNMP community names, so store it like
> other administrative data and never attach it to a public issue.

**Requirements:** 64-bit Windows 10, 11 or Windows Server 2016 or later. Restoring requires administrator rights.

## Limitations

- WSD ports and vendor ports (such as ZDesigner Port Monitor) have to be replaced with a TCP/IP port. The program suggests
  the address when it can find it.
- Printers that belong to programs such as PDFCreator are installed together with those programs.
- Seagull drivers may keep some settings outside the print spooler. Those settings are not in the backup.
- Account settings are restored only if the account is signed in or its service is running.
- Printers are not published in Active Directory.
- The program is not digitally signed. SmartScreen may show a warning, and Smart App Control in Windows 11 may block it.

<details>
<summary><b>Inside a .pbak file</b></summary>

<br>

It is a regular ZIP archive. `manifest.json` describes printers, ports, drivers and permissions, and the `drivers` folder
holds driver packages. Every file has a SHA-256 checksum that is verified right after saving and before installation.

</details>

## Building from source

You need [Rust](https://rustup.rs/) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/external-user-84/PrintersBackup.git
cd PrintersBackup
cargo build --release
```

The program is written to `target/release/PrintersBackup.exe`.

<details>
<summary><b>Tests</b></summary>

<br>

| Command | What it does |
|---|---|
| `cargo test` | unit tests |
| `cargo test --test live_backup -- --ignored --nocapture` | backup and report from this computer's real printers, without changing the system |
| `cargo run --features demo` | the window with sample data, as in the screenshots |

</details>

## Help and contributing

[Open an issue](https://github.com/external-user-84/PrintersBackup/issues/new/choose) if something does not work or is missing. Results from other printers and Windows
versions are especially useful. Remove names, addresses and accounts from any log or report before you attach it.

Version history (in Polish): [CHANGELOG.md](CHANGELOG.md).

## License

[GPL-2.0-or-later](LICENSE), © Jakub Górny. The program comes without any warranty. Printer brands and model names belong to
their owners, and this project is not affiliated with them.
