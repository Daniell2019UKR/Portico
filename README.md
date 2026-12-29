# Portico

Portico installs and updates portable Windows applications from GitHub Releases. It is written in Rust and has a Russian desktop interface inspired by Material 3 Expressive. It follows the Windows accent color and light or dark app theme.

## Install

Download [Portico-Setup.exe](https://github.com/Daniell2019UKR/Portico/releases/latest/download/Portico-Setup.exe) for Windows x64 and run it. Setup installs for your Windows account, adds a Start menu shortcut and registers Portico in Installed apps.

1. Paste a public GitHub repository or release link in the Library.
2. Choose a portable ZIP archive or standalone EXE. Portico suggests a Windows package and identifies a launch executable inside ZIP archives.
3. Launch the app from Portico or the Start menu. Manage updates and removal from Portico.

To install a package already on your computer, use **Выбрать EXE или ZIP** or **Выбрать папку** in the Library. Choose the launch executable and confirm the application name. Portico copies the selected package into its library and adds the usual Start menu and Windows uninstall entries. Local packages work without GitHub.

To update a local installation from GitHub, open **Ещё → Привязать GitHub…** on its Library card. Enter the public repository or release URL, enter the installed release tag if known, and choose the corresponding Windows portable asset. With an empty tag, the first check offers or installs the latest release. Linking enables per-app automatic updates, which follow the global update setting. Use **Изменить источник GitHub…** to choose a different asset if its naming scheme changes.

Portico checks GitHub at startup if a check is due, then every six hours, including while it runs in the Windows notification area. Closing the window sends Portico to the tray. Use the tray icon to reopen it, check for updates, or quit. In **Настройки → Запуск Windows**, enable **Запускать Portico при входе в Windows** to start in the tray when you sign in. This setting is off by default.

Automatic updates are enabled for Portico. Managed apps can opt in individually. If an upstream release changes its naming scheme, select the new file manually. GitHub API rate limits apply.

While Portico is in the tray, it sends silent Windows notifications for newly found releases and completed updates. A check groups multiple apps into one notification. Portico remembers pending releases it has already announced so repeated checks do not repeat the same notification.

Managed packages are installed side by side per release. If a portable app saves settings beside its executable, its previous version's settings remain in that version's folder. The Open folder action shows the current installation. Removing an app deletes all versions installed by Portico.

## Build and release

Use stable Rust, Microsoft C++ Build Tools and a Windows SDK.

```powershell
cargo test --locked
$env:PORTICO_UPDATE_REPO = 'Daniell2019UKR/Portico'
cargo build --release --locked
Copy-Item target/release/portico.exe Portico-Setup.exe
```

Set PORTICO_UPDATE_REPO to your own GitHub repository when distributing a fork. The release workflow builds and publishes Portico.exe and Portico-Setup.exe from each version tag. Update Cargo.toml and Cargo.lock before pushing a matching tag. Portico verifies the SHA-256 digest supplied by GitHub before replacing its executable. The Windows binaries are unsigned.
