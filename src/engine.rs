use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek};
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct App {
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub launch: PathBuf,
    pub automatic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<LocalApp>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LocalApp {
    id: String,
    name: String,
}
impl App {
    pub fn id(&self) -> &str {
        self.local.as_ref().map_or(&self.repo, |local| &local.id)
    }

    pub fn name(&self) -> &str {
        self.local.as_ref().map_or_else(
            || self.repo.rsplit('/').next().unwrap_or(&self.repo),
            |local| &local.name,
        )
    }

    pub fn has_update(&self, release: &Release) -> bool {
        if release.tag_name == self.tag {
            return false;
        }
        if self.local.is_some() {
            if let (Ok(latest), Ok(installed)) = (
                semver::Version::parse(release.tag_name.trim_start_matches('v')),
                semver::Version::parse(self.tag.trim_start_matches('v')),
            ) {
                return latest.cmp_precedence(&installed).is_gt();
            }
        }
        true
    }

    fn folder_key(&self) -> Result<String> {
        if let Some(local) = &self.local {
            let digits = local
                .id
                .strip_prefix("local-")
                .ok_or("Недопустимый идентификатор программы.")?;
            if digits.len() != 32 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("Недопустимый идентификатор программы.".into());
            }
            Ok(local.id.clone())
        } else {
            Ok(slug(&repo(&self.repo)?))
        }
    }

    fn shortcut_name(&self) -> String {
        match &self.local {
            Some(local) => {
                let name = if valid_local_name(&local.name) {
                    &local.name
                } else {
                    "Программа"
                };
                let suffix = local
                    .id
                    .strip_prefix("local-")
                    .unwrap_or_default()
                    .trim_start_matches('0');
                format!("{name} ({suffix})")
            }
            None => slug(&self.repo),
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    pub apps: Vec<App>,
    pub auto_update: bool,
    pub self_repo: String,
    pub last_check: u64,
    pub notified_updates: std::collections::BTreeMap<String, String>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            apps: Vec::new(),
            auto_update: true,
            self_repo: option_env!("PORTICO_UPDATE_REPO").unwrap_or("").into(),
            last_check: 0,
            notified_updates: Default::default(),
        }
    }
}
pub fn base() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())).join("Portico")
}
pub fn lock() -> Result<fs::File> {
    fs::create_dir_all(base())?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base().join("portico.lock"))?;
    file.try_lock()
        .map_err(|_| "Portico или установщик уже открыт. Закройте его и попробуйте ещё раз.")?;
    Ok(file)
}
pub fn load() -> Result<State> {
    let path = base().join("library.json");
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(e.into()),
    }
}
pub fn save(state: &State) -> Result<()> {
    fs::create_dir_all(base())?;
    let tmp = base().join("library.json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(state)?)?;
    fs::rename(tmp, base().join("library.json"))?;
    Ok(())
}
pub fn repo(input: &str) -> Result<String> {
    let input = input.trim().trim_end_matches('/');
    let raw = input.strip_prefix("https://github.com/").unwrap_or(input);
    let mut parts = raw.split('/');
    let owner = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("").trim_end_matches(".git");
    let valid = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    };
    if !valid(owner) || !valid(name) {
        return Err("Укажите ссылку на репозиторий GitHub (владелец/репозиторий).".into());
    }
    Ok(format!("{owner}/{name}"))
}
pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(concat!("Portico/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(180))
        .build()?)
}
pub fn release(repo: &str) -> Result<Release> {
    let repo = self::repo(repo)?;
    Ok(client()?
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()?
        .error_for_status()?
        .json()?)
}
fn score(name: &str) -> i32 {
    let s = name.to_ascii_lowercase();
    if !(s.ends_with(".zip") || s.ends_with(".exe"))
        || [
            "linux",
            "darwin",
            "macos",
            "osx",
            "android",
            "source",
            "debug",
            "symbols",
            "setup",
            "installer",
            "install.exe",
            "arm64",
            "aarch64",
            "linux64",
        ]
        .iter()
        .any(|x| s.contains(x))
    {
        return -1;
    }
    if s.contains("x86") && !s.contains("x86_64") && !s.contains("x86-64") {
        return 0;
    }
    let mut score = 1;
    if s.contains("portable") {
        score += 20;
    }
    if s.contains("win") {
        score += 10;
    }
    if ["x64", "amd64", "x86_64", "x86-64"]
        .iter()
        .any(|x| s.contains(x))
    {
        score += 5;
    }
    if s.ends_with(".zip") {
        score += 2;
    }
    score
}
pub fn candidates(release: &Release) -> Vec<Asset> {
    let mut result: Vec<_> = release
        .assets
        .iter()
        .filter(|a| score(&a.name) >= 0)
        .cloned()
        .collect();
    result.sort_by_key(|a| std::cmp::Reverse(score(&a.name)));
    result
}
fn pattern(name: &str) -> String {
    {
        let mut result = String::new();
        let mut digit = false;
        for c in name.to_ascii_lowercase().chars() {
            if c.is_ascii_digit() {
                if !digit {
                    result.push('#');
                }
                digit = true;
            } else {
                result.push(c);
                digit = false;
            }
        }
        result
    }
}
pub fn matching(app: &App, rel: &Release) -> Result<Asset> {
    let mut candidates = candidates(rel);
    if let Some(index) = candidates
        .iter()
        .position(|asset| asset.name.eq_ignore_ascii_case(&app.asset))
    {
        return Ok(candidates.swap_remove(index));
    }
    let wanted = pattern(&app.asset);
    let mut matches = candidates
        .into_iter()
        .filter(|asset| pattern(&asset.name) == wanted);
    match (matches.next(), matches.next()) {
        (Some(asset), None) => Ok(asset),
        _ => Err("Имя пакета релиза изменилось. Выберите новый файл вручную.".into()),
    }
}
fn slug(repo: &str) -> String {
    repo.to_ascii_lowercase().replace('/', "!")
}
fn safe_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        return false;
    }
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}
fn download(asset: &Asset, target: &Path) -> Result<()> {
    if !asset
        .browser_download_url
        .starts_with("https://github.com/")
    {
        return Err("Неожиданный адрес загрузки пакета".into());
    }
    const MAX_DOWNLOAD: u64 = 2 * 1024 * 1024 * 1024;
    if asset.size == 0 || asset.size > MAX_DOWNLOAD {
        return Err("Неподдерживаемый размер загрузки".into());
    }
    let response = client()?
        .get(&asset.browser_download_url)
        .send()?
        .error_for_status()?;
    let mut response = io::Read::take(response, asset.size + 1);
    let mut file = fs::File::create(target)?;
    let bytes = io::copy(&mut response, &mut file)?;
    if asset.size != 0 && bytes != asset.size {
        return Err("Файл загрузился не полностью".into());
    }
    file.sync_all()?;
    drop(file);
    if let Some(expected) = &asset.digest {
        let mut digest = Sha256::new();
        io::copy(&mut fs::File::open(target)?, &mut digest)?;
        if !expected.eq_ignore_ascii_case(&format!("sha256:{:x}", digest.finalize())) {
            return Err("Контрольная сумма файла отличается от указанной в релизе GitHub.".into());
        }
    }
    Ok(())
}
fn extract(zip: &Path, dir: &Path, zone: Option<&[u8]>) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(zip)?)?;
    if archive.len() > 50_000 {
        return Err("В ZIP слишком много файлов".into());
    }
    let mut expanded = 0u64;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        expanded = expanded
            .checked_add(entry.size())
            .ok_or("Распакованный ZIP слишком большой")?;
        if expanded > 8 * 1024 * 1024 * 1024 {
            return Err("Распакованный ZIP слишком большой".into());
        }
        let path = entry
            .enclosed_name()
            .ok_or("Недопустимый путь в ZIP")?
            .to_owned();
        if path
            .components()
            .any(|p| !safe_filename(&p.as_os_str().to_string_lossy()))
        {
            return Err("Недопустимое имя файла в ZIP".into());
        }
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err("В ZIP есть символическая ссылка".into());
        }
        let dest = dir.join(path);
        if entry.is_dir() {
            fs::create_dir_all(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let expected = entry.size();
            let mut limited = io::Read::take(entry, expected + 1);
            if io::copy(&mut limited, &mut fs::File::create_new(&dest)?)? != expected {
                return Err("Размер файла в ZIP не совпадает с заявленным".into());
            }
            if let Some(zone) = zone {
                fs::write(zone_path(&dest), zone)?;
            }
        }
    }
    Ok(())
}
fn is_windows_exe(path: &Path) -> bool {
    (|| -> io::Result<bool> {
        let mut file = fs::File::open(path)?;
        let mut dos = [0; 64];
        file.read_exact(&mut dos)?;
        if &dos[..2] != b"MZ" {
            return Ok(false);
        }
        let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
        file.seek(io::SeekFrom::Start(u64::from(offset)))?;
        let mut header = [0; 24];
        file.read_exact(&mut header)?;
        let machine = u16::from_le_bytes([header[4], header[5]]);
        let flags = u16::from_le_bytes([header[22], header[23]]);
        Ok(&header[..4] == b"PE\0\0"
            && matches!(machine, 0x8664 | 0x014c)
            && flags & 0x2002 == 0x0002)
    })()
    .unwrap_or(false)
}
fn executables(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let mut directories = vec![dir.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                directories.push(path);
            } else if has_extension(&path, "exe") && is_windows_exe(&path) {
                found.push(path);
            }
        }
    }
    Ok(())
}
fn choose_exe(dir: &Path, repo: &str, previous: Option<&Path>) -> Result<PathBuf> {
    let mut found = Vec::new();
    executables(dir, &mut found)?;
    sort_executables(
        &mut found,
        repo.rsplit('/').next().unwrap_or(repo),
        previous,
    );
    found
        .into_iter()
        .next()
        .ok_or_else(|| "В архиве нет подходящего EXE".into())
}

fn sort_executables(found: &mut [PathBuf], name: &str, previous: Option<&Path>) {
    let normalize = |s: &str| {
        s.to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
    };
    let name = normalize(name);
    found.sort_by_key(|p| {
        let stem = p.file_stem().unwrap_or_default().to_string_lossy();
        let n = normalize(&stem);
        let same = previous
            .and_then(Path::file_name)
            .is_some_and(|old| old.eq_ignore_ascii_case(p.file_name().unwrap_or_default()));
        let utility = [
            "uninstall",
            "update",
            "crash",
            "helper",
            "setup",
            "install",
            "redist",
            "webview",
            "service",
        ]
        .iter()
        .any(|x| n.contains(x));
        (
            if same {
                0
            } else if n == name {
                1
            } else if !utility && !name.is_empty() && n.contains(&name) {
                2
            } else if !utility {
                3
            } else {
                4
            },
            p.components().count(),
        )
    });
}

fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(wanted))
}

pub fn valid_local_name(name: &str) -> bool {
    name.encode_utf16().count() <= 80 && safe_filename(name)
}

fn zone_path(path: &Path) -> std::ffi::OsString {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    name
}

fn archive_zone(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match fs::File::open(zone_path(path)) {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error.into()),
    };
    let mut zone = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut zone)?;
    if zone.len() > 64 * 1024 {
        return Err("Слишком большая метка происхождения ZIP.".into());
    }
    Ok(Some(zone))
}

fn checked_source(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    const REPARSE_POINT: u32 = 0x400;
    if metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err("В исходном пакете есть ссылка или точка подключения.".into());
    }
    Ok(metadata)
}

fn copy_package_tree(source: &Path, destination: &Path) -> Result<()> {
    let mut directories = vec![(source.to_owned(), destination.to_owned())];
    while let Some((source, destination)) = directories.pop() {
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            if !safe_filename(&entry.file_name().to_string_lossy()) {
                return Err("В папке есть имя, которое нельзя безопасно скопировать.".into());
            }
            let target = destination.join(entry.file_name());
            let metadata = checked_source(&entry.path())?;
            if metadata.is_dir() {
                fs::create_dir(&target)?;
                directories.push((entry.path(), target));
            } else if metadata.is_file() {
                fs::copy(entry.path(), target)?;
            }
        }
    }
    Ok(())
}

pub struct LocalImport {
    id: String,
    folder: PathBuf,
    committed: bool,
    pub source: String,
    pub executables: Vec<PathBuf>,
}

impl Drop for LocalImport {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }
}

pub fn prepare_local(source: &Path) -> Result<LocalImport> {
    let metadata = checked_source(source)?;
    let source = fs::canonicalize(source)?;
    let label = source
        .file_name()
        .ok_or("Выберите файл или папку программы.")?;
    if !metadata.is_dir() && !has_extension(&source, "exe") && !has_extension(&source, "zip") {
        return Err("Выберите EXE, ZIP или папку программы.".into());
    }
    if metadata.is_file()
        && has_extension(&source, "exe")
        && !safe_filename(&label.to_string_lossy())
    {
        return Err("Недопустимое имя EXE.".into());
    }
    fs::create_dir_all(base())?;
    let apps = base().join("apps");
    let location = if apps.exists() {
        fs::canonicalize(&apps)?
    } else {
        fs::canonicalize(base())?.join("apps")
    };
    if metadata.is_dir() && location.starts_with(&source) {
        return Err("Выберите папку программы вне родительской папки библиотеки Portico.".into());
    }
    fs::create_dir_all(&apps)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let id = format!("local-{stamp:032x}");
    let folder = apps.join(&id);
    fs::create_dir(&folder)?;
    let mut import = LocalImport {
        id,
        folder,
        committed: false,
        source: label.to_string_lossy().into_owned(),
        executables: Vec::new(),
    };
    if metadata.is_dir() {
        copy_package_tree(&source, &import.folder)?;
    } else if has_extension(&source, "zip") {
        extract(&source, &import.folder, archive_zone(&source)?.as_deref())?;
    } else {
        fs::copy(&source, import.folder.join(label))?;
    }
    executables(&import.folder, &mut import.executables)?;
    if import.executables.is_empty() {
        return Err("В пакете нет подходящего EXE для Windows.".into());
    }
    let name = if metadata.is_dir() {
        label
    } else {
        source.file_stem().unwrap_or(label)
    };
    sort_executables(&mut import.executables, &name.to_string_lossy(), None);
    for exe in &mut import.executables {
        *exe = exe.strip_prefix(&import.folder)?.to_owned();
    }
    Ok(import)
}

pub fn install_local(
    mut import: LocalImport,
    index: usize,
    name: String,
    state: &mut State,
) -> Result<App> {
    let name = name.trim();
    if !valid_local_name(name) {
        return Err("Укажите допустимое название приложения.".into());
    }
    let executable = import
        .executables
        .get(index)
        .ok_or("Выберите EXE для запуска.")?;
    let app = App {
        repo: String::new(),
        tag: String::new(),
        asset: import.source.clone(),
        launch: import.folder.join(executable),
        automatic: false,
        local: Some(LocalApp {
            id: import.id.clone(),
            name: name.into(),
        }),
    };
    shortcut(&app.shortcut_name(), &app.launch)?;
    if let Err(error) = register_app(&app) {
        let _ = unregister_app(&app);
        return Err(error);
    }
    state.apps.push(app.clone());
    if let Err(error) = save(state) {
        state.apps.pop();
        let _ = unregister_app(&app);
        return Err(error);
    }
    import.committed = true;
    Ok(app)
}

pub fn link_local(
    state: &mut State,
    id: &str,
    repository: &str,
    installed_tag: &str,
    asset: &Asset,
) -> Result<()> {
    let repository = repo(repository)?;
    if score(&asset.name) < 0 || !safe_filename(&asset.name) {
        return Err("Выберите portable-пакет для Windows.".into());
    }
    let index = state
        .apps
        .iter()
        .position(|app| app.id() == id && app.local.is_some())
        .ok_or("Локальная программа отсутствует в библиотеке.")?;
    let old = state.apps[index].clone();
    let app = &mut state.apps[index];
    app.automatic = app.repo.is_empty() || app.automatic;
    app.repo = repository;
    app.tag = installed_tag.trim().into();
    app.asset = asset.name.clone();
    if let Err(error) = save(state) {
        state.apps[index] = old;
        return Err(error);
    }
    Ok(())
}
fn script(code: &str, vars: &[(&str, &std::ffi::OsStr)]) -> Result<()> {
    let mut cmd = Command::new("powershell.exe");
    let code = format!("[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new(); {code}");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &code]);
    for (k, v) in vars {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let result = cmd.output()?;
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned().into());
    }
    Ok(())
}
fn shortcut(name: &str, exe: &Path) -> Result<()> {
    script(
        r#"$ErrorActionPreference='Stop'; $dir=Join-Path ([Environment]::GetFolderPath('Programs')) 'Portico'; New-Item -ItemType Directory -Force -Path $dir | Out-Null; $s=(New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $dir ($env:PORTICO_NAME+'.lnk'))); $s.TargetPath=$env:PORTICO_EXE; $s.WorkingDirectory=Split-Path $env:PORTICO_EXE; $s.Save()"#,
        &[
            ("PORTICO_NAME", name.as_ref()),
            ("PORTICO_EXE", exe.as_os_str()),
        ],
    )
}
fn remove_shortcut(name: &str) -> Result<()> {
    script(
        r#"$ErrorActionPreference='Stop'; $p=Join-Path (Join-Path ([Environment]::GetFolderPath('Programs')) 'Portico') ($env:PORTICO_NAME+'.lnk'); for($attempt=0;$attempt -lt 12;$attempt++){ if(!(Test-Path -LiteralPath $p)){break}; try {Remove-Item -LiteralPath $p -Force -ErrorAction Stop; break} catch {if($attempt -eq 11){throw}; Start-Sleep -Milliseconds 250} }"#,
        &[("PORTICO_NAME", name.as_ref())],
    )
}
pub fn install(
    repo: &str,
    rel: &Release,
    asset: &Asset,
    state: &mut State,
    existing: Option<usize>,
) -> Result<App> {
    let repository = self::repo(repo)?;
    let repo = repository.as_str();
    if !safe_filename(&asset.name) {
        return Err("Недопустимое имя пакета".into());
    }
    let old = existing.map(|index| state.apps[index].clone());
    let key = match &old {
        Some(app) => app.folder_key()?,
        None => slug(repo),
    };
    let parent = base().join("apps").join(key);
    fs::create_dir_all(&parent)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let version = parent.join(format!("release-{stamp}"));
    fs::create_dir(&version)?;
    let result = (|| {
        let payload = version.join(&asset.name);
        download(asset, &payload)?;
        if asset.name.to_ascii_lowercase().ends_with(".zip") {
            extract(&payload, &version, None)?;
            fs::remove_file(&payload)?;
        }
        let launch = choose_exe(&version, repo, old.as_ref().map(|a| a.launch.as_path()))?;
        let app = App {
            repo: repo.into(),
            tag: rel.tag_name.clone(),
            asset: asset.name.clone(),
            launch,
            automatic: old.as_ref().is_some_and(|a| a.automatic),
            local: old.as_ref().and_then(|a| a.local.clone()),
        };
        let commit = (|| {
            shortcut(&app.shortcut_name(), &app.launch)?;
            register_app(&app)?;
            if let Some(index) = existing {
                state.apps[index] = app.clone();
            } else {
                state.apps.push(app.clone());
            }
            if let Err(error) = save(state) {
                if let (Some(index), Some(old)) = (existing, &old) {
                    state.apps[index] = old.clone();
                } else {
                    state.apps.pop();
                }
                return Err(error);
            }
            Ok(())
        })();
        if let Err(error) = commit {
            if let Some(old) = &old {
                let _ = shortcut(&old.shortcut_name(), &old.launch);
                let _ = register_app(old);
            } else {
                let _ = unregister_app(&app);
            }
            return Err(error);
        }
        Ok(app)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&version);
    }
    result
}
fn register_app(app: &App) -> Result<()> {
    let manager = std::env::current_exe()?;
    let key = format!("Portico_{}", slug(app.id()));
    script(
        r#"$ErrorActionPreference='Stop'; $r=Join-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' $env:PORTICO_KEY; New-Item -Path $r -Force | Out-Null; New-ItemProperty $r DisplayName -Value $env:PORTICO_NAME -Force | Out-Null; if($env:PORTICO_VERSION){ New-ItemProperty $r DisplayVersion -Value $env:PORTICO_VERSION -Force | Out-Null }; New-ItemProperty $r DisplayIcon -Value $env:PORTICO_EXE -Force | Out-Null; New-ItemProperty $r UninstallString -Value ('"'+$env:PORTICO_MANAGER+'" --remove-app "'+$env:PORTICO_REPO+'"') -Force | Out-Null"#,
        &[
            ("PORTICO_KEY", key.as_ref()),
            ("PORTICO_NAME", app.name().as_ref()),
            ("PORTICO_REPO", app.id().as_ref()),
            ("PORTICO_VERSION", app.tag.as_ref()),
            ("PORTICO_EXE", app.launch.as_os_str()),
            ("PORTICO_MANAGER", manager.as_os_str()),
        ],
    )
}
pub fn remove_registered(input: &str) -> Result<()> {
    let _lock = lock()?;
    let mut state = load()?;
    let app = state
        .apps
        .iter()
        .find(|a| a.id().eq_ignore_ascii_case(input))
        .cloned()
        .ok_or("Приложение отсутствует в библиотеке")?;
    remove(&app)?;
    state.apps.retain(|a| a.id() != app.id());
    save(&state)
}
pub fn launch(app: &App) -> Result<()> {
    Command::new(&app.launch)
        .current_dir(app.launch.parent().ok_or("Недопустимый путь запуска")?)
        .spawn()?;
    Ok(())
}
pub fn remove(app: &App) -> Result<()> {
    let tree = base().join("apps").join(app.folder_key()?);
    if tree.exists() {
        fs::remove_dir_all(tree)?;
    }
    unregister_app(app)
}

fn unregister_app(app: &App) -> Result<()> {
    remove_shortcut(&app.shortcut_name())?;
    script(
        r#"$ErrorActionPreference='Stop'; $r=Join-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' $env:PORTICO_KEY; if(Test-Path $r){Remove-Item $r -Force}"#,
        &[(
            "PORTICO_KEY",
            format!("Portico_{}", slug(app.id())).as_ref(),
        )],
    )?;
    Ok(())
}
pub fn open_folder(app: &App) -> Result<()> {
    Command::new("explorer.exe")
        .arg(app.launch.parent().ok_or("Недопустимый путь")?)
        .spawn()?;
    Ok(())
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn manager_exe() -> PathBuf {
    base().join("Portico.exe")
}
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn startup_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

pub fn startup_enabled() -> Result<bool> {
    let value = windows_registry::CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string("Portico"));
    match value {
        Ok(value) => Ok(value.eq_ignore_ascii_case(&startup_command(&manager_exe()))),
        Err(error) if matches!(error.code().0 as u32, 0x80070002 | 0x80070003) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub fn set_startup(enabled: bool) -> Result<()> {
    let target = manager_exe();
    if enabled {
        if std::env::current_exe()? != target {
            return Err("Для автозапуска установите Portico через Portico-Setup.exe.".into());
        }
        windows_registry::CURRENT_USER
            .create(RUN_KEY)?
            .set_string("Portico", startup_command(&target))?;
    } else if startup_enabled()? {
        windows_registry::CURRENT_USER
            .create(RUN_KEY)?
            .remove_value("Portico")?;
    }
    Ok(())
}

pub fn install_manager() -> Result<()> {
    let lock = lock()?;
    let target = manager_exe();
    if std::env::current_exe()? != target {
        fs::copy(std::env::current_exe()?, &target)?;
    }
    shortcut("Portico", &target)?;
    register_manager(&target)?;
    drop(lock);
    Command::new(target).spawn()?;
    Ok(())
}
pub fn register_manager(target: &Path) -> Result<()> {
    script(
        r#"$ErrorActionPreference='Stop'; $r='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Portico'; New-Item -Path $r -Force | Out-Null; New-ItemProperty $r DisplayName -Value 'Portico' -Force | Out-Null; New-ItemProperty $r DisplayVersion -Value $env:PORTICO_VERSION -Force | Out-Null; New-ItemProperty $r DisplayIcon -Value $env:PORTICO_EXE -Force | Out-Null; New-ItemProperty $r UninstallString -Value ('"'+$env:PORTICO_EXE+'" --uninstall') -Force | Out-Null"#,
        &[
            ("PORTICO_EXE", target.as_os_str()),
            ("PORTICO_VERSION", env!("CARGO_PKG_VERSION").as_ref()),
        ],
    )
}
pub fn uninstall_manager() -> Result<()> {
    let _lock = lock()?;
    if !load()?.apps.is_empty() {
        return Err("Перед удалением Portico удалите управляемые приложения из библиотеки.".into());
    }
    set_startup(false)?;
    remove_shortcut("Portico")?;
    crate::notifications::unregister();
    script(
        r#"$ErrorActionPreference='Stop'; Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Portico' -ErrorAction SilentlyContinue; Start-Process powershell.exe -WindowStyle Hidden -ArgumentList '-NoProfile -Command Start-Sleep -Seconds 3; Remove-Item -LiteralPath (Join-Path $env:LOCALAPPDATA ''Portico\Portico.exe'') -Force'"#,
        &[],
    )?;
    Ok(())
}
pub fn self_release(input: &str) -> Result<Option<(Release, Asset)>> {
    if input.trim().is_empty() {
        return Ok(None);
    }
    let rel = release(&repo(input)?)?;
    let version = semver::Version::parse(rel.tag_name.trim_start_matches('v'))?;
    if version <= semver::Version::parse(env!("CARGO_PKG_VERSION"))? {
        return Ok(None);
    }
    let asset = rel
        .assets
        .iter()
        .find(|a| a.name == "Portico.exe")
        .cloned()
        .ok_or("В релизе нет Portico.exe")?;
    Ok(Some((rel, asset)))
}
pub fn update_self(asset: &Asset, background: bool) -> Result<()> {
    let target = std::env::current_exe()?;
    if target != manager_exe() {
        return Err("Для автообновления установите Portico через Portico-Setup.exe.".into());
    }
    let dir = base()
        .join("self-update")
        .join(format!("{}-{}", now(), std::process::id()));
    fs::create_dir_all(&dir)?;
    let payload = dir.join("Portico.new.exe");
    if asset.digest.is_none() {
        return Err("У релиза Portico отсутствует контрольная сумма SHA-256.".into());
    }
    download(asset, &payload)?;
    if !is_windows_exe(&payload) {
        return Err("Пакет обновления не является исполняемым файлом Windows.".into());
    }
    let helper = dir.join("Portico.replacer.exe");
    fs::copy(&target, &helper)?;
    let mut command = Command::new(helper);
    command.arg("--replace-self").arg(target).arg(payload);
    if background {
        command.arg("--background");
    }
    command.spawn()?;
    Ok(())
}
pub fn replace_self(args: &[String]) -> Result<()> {
    let target = PathBuf::from(args.get(2).ok_or("Не указан файл для замены")?);
    let payload = PathBuf::from(args.get(3).ok_or("Не указан файл обновления")?);
    if target != manager_exe()
        || payload.file_name().and_then(|name| name.to_str()) != Some("Portico.new.exe")
        || payload.parent().and_then(Path::parent) != Some(base().join("self-update").as_path())
    {
        return Err("Недопустимый путь для обновления".into());
    }
    let backup = payload.with_file_name("Portico.previous.exe");
    for _ in 0..40 {
        if fs::rename(&target, &backup).is_ok() {
            if let Err(e) = fs::rename(&payload, &target) {
                let _ = fs::rename(&backup, &target);
                return Err(e.into());
            }
            let mut command = Command::new(&target);
            command.arg("--updated");
            if args.iter().skip(4).any(|arg| arg == "--background") {
                command.arg("--background");
            }
            if let Err(e) = command.spawn() {
                fs::rename(&target, &payload)?;
                fs::rename(&backup, &target)?;
                return Err(e.into());
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("Закройте Portico перед обновлением.".into())
}
pub fn message(text: &str) {
    let _ = script(
        r#"Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.MessageBox]::Show($env:PORTICO_MESSAGE, 'Portico') | Out-Null"#,
        &[("PORTICO_MESSAGE", text.as_ref())],
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_display_name_does_not_replace_the_installation_id() {
        let old_app: App = serde_json::from_str(
            r#"{"repo":"author/program","tag":"v1","asset":"program.exe","launch":"program.exe","automatic":true}"#,
        ).unwrap();
        assert_eq!(old_app.id(), "author/program");
        assert_eq!(old_app.name(), "program");
        assert!(old_app.local.is_none());
        assert!(valid_local_name("Моя программа"));
        assert!(!valid_local_name("..\\other"));
        assert!(!valid_local_name("NUL"));
    }
    #[test]
    fn linked_local_release_respects_installed_version_and_selected_asset() -> Result<()> {
        let mut app: App = serde_json::from_str(
            r#"{"repo":"author/program","tag":"v1.2.3","asset":"program-1.2.3-portable.zip","launch":"program.exe","automatic":true,"local":{"id":"local-00000000000000000000000000000001","name":"My program"}}"#,
        )?;
        let mut release: Release = serde_json::from_str(
            r#"{"tag_name":"v1.2.2","assets":[{"name":"program-1.2.4-portable.zip","browser_download_url":"","size":10},{"name":"program-1.2.4-portable.exe","browser_download_url":"","size":10}]}"#,
        )?;
        assert!(!app.has_update(&release));
        release.tag_name = "v1.2.3".into();
        assert!(!app.has_update(&release));
        release.tag_name = "v1.2.4".into();
        assert!(app.has_update(&release));
        assert_eq!(matching(&app, &release)?.name, "program-1.2.4-portable.zip");
        assert_eq!(app.folder_key()?, "local-00000000000000000000000000000001");
        app.tag.clear();
        assert!(app.has_update(&release));
        Ok(())
    }
    #[test]
    fn windows_startup_quotes_the_install_path() {
        assert_eq!(
            startup_command(Path::new(r"C:\Users\Test User\Portico\Portico.exe")),
            r#""C:\Users\Test User\Portico\Portico.exe" --background"#
        );
    }
    #[test]
    fn windows_names_and_asset_versions() {
        assert!(!safe_filename("NUL.txt"));
        assert!(!safe_filename("COM1.exe"));
        assert!(!safe_filename("x:stream"));
        assert!(safe_filename("Sonor.exe"));
        assert_eq!(
            pattern("Sonor-1.0.9-win-x64-portable.zip"),
            pattern("Sonor-1.0.12-win-x64-portable.zip")
        );
    }
    #[test]
    fn github_urls() {
        assert_eq!(
            repo("https://github.com/mauneven/sonor/releases/latest").unwrap(),
            "mauneven/sonor"
        );
        assert!(repo("https://evil.example/a/b").is_err());
    }
    #[test]
    fn prioritize_portable() {
        assert!(score("Sonor-1.0-win-x64-portable.zip") > score("Sonor.exe"));
        assert_eq!(score("Sonor-Setup.exe"), -1);
        assert_eq!(score("Sonor-linux.zip"), -1);
    }
    #[test]
    #[ignore = "downloads a real GitHub release and briefly creates a Windows shortcut and uninstall entry"]
    fn sonor_live_smoke() -> Result<()> {
        if std::env::var_os("PORTICO_LIVE_TEST").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return Err("Use an isolated LOCALAPPDATA and set PORTICO_LIVE_TEST=1.".into());
        }
        let release = release("mauneven/sonor")?;
        let asset = candidates(&release)
            .into_iter()
            .next()
            .ok_or("No Sonor portable asset")?;
        assert!(asset.name.ends_with("-portable.zip"));
        assert!(asset.digest.is_some());
        let mut state = load()?;
        let app = install(
            "Portico-Smoke-Test/Sonor",
            &release,
            &asset,
            &mut state,
            None,
        )?;
        assert!(app.launch.ends_with("Sonor.exe"));
        assert!(app.launch.is_file());
        assert_eq!(load()?.apps[0].tag, release.tag_name);
        let import = prepare_local(&app.launch)?;
        let local = install_local(
            import,
            0,
            "Portico linked Sonor smoke test".into(),
            &mut state,
        )?;
        link_local(&mut state, local.id(), "mauneven/sonor", "", &asset)?;
        state = load()?;
        let linked = state.apps[1].clone();
        assert!(linked.has_update(&release));
        assert!(linked.automatic);
        let selected = matching(&linked, &release)?;
        let updated = install(&linked.repo, &release, &selected, &mut state, Some(1))?;
        assert_eq!(updated.id(), local.id());
        assert_eq!(updated.name(), local.name());
        assert_eq!(updated.shortcut_name(), local.shortcut_name());
        assert!(updated.launch.starts_with(local.launch.parent().unwrap()));
        assert!(local.launch.is_file());
        assert!(updated.launch.is_file());
        assert!(!updated.has_update(&release));
        assert_eq!(load()?.apps[1].tag, release.tag_name);
        remove(&updated)?;
        assert!(!updated.launch.exists());
        assert!(!local.launch.exists());
        assert!(app.launch.exists());
        remove(&app)?;
        state.apps.clear();
        save(&state)?;
        assert!(!app.launch.exists());
        Ok(())
    }
}
