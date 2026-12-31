//! Codex profiles: isolated homes, persistent selection and explicit login.
//!
//! Profile A always keeps the existing `CODEX_HOME` handling (with `~/.codex`
//! as fallback). Profiles B through H are fixed, separately owned directories
//! that are only created by an explicit login, never by discovery or quota
//! checks.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use anyhow::{Result, anyhow, bail};

const SELECTION_FILE: &str = "account";
const SELECTION_LIMIT: u64 = 16;
/// Ambient API-key/token overrides that must never leak into an isolated
/// profile's login. They are unsets only, never read.
const ISOLATED_ENV_OVERRIDES: [&str; 3] = ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"];

/// A Codex ChatGPT profile. `A` is the pre-existing home; `B` through `H` are
/// isolated homes.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Account {
    #[default]
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
}

impl Account {
    /// Every profile in index order.
    pub const ALL: [Account; 8] = [
        Self::A,
        Self::B,
        Self::C,
        Self::D,
        Self::E,
        Self::F,
        Self::G,
        Self::H,
    ];

    /// Position in `ALL`: A is 0, H is 7.
    pub fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
            Self::C => 2,
            Self::D => 3,
            Self::E => 4,
            Self::F => 5,
            Self::G => 6,
            Self::H => 7,
        }
    }

    /// Codex home directory for this profile. For A this is the current
    /// `CODEX_HOME` (supporting `~`) or `~/.codex`; for B through H the fixed
    /// paths under `~/.local/share/ccx/codex-b` through `codex-h`.
    pub fn home(self) -> PathBuf {
        let codex_home = env::var_os("CODEX_HOME");
        home_from(self, codex_home.as_deref(), &crate::home())
    }

    /// Persisted UI selection. Missing, unreadable or invalid files mean A.
    pub fn selected() -> Self {
        read_selection(&selection_path())
    }

    /// Persist the selected profile atomically. Any profile A through H can be
    /// stored.
    pub fn select(self) -> Result<()> {
        write_selection(&selection_path(), self)
    }

    /// A is always available. B through H are available only when their exact
    /// directory already exists as a real 0700 directory owned by us, separate
    /// from A.
    pub fn available(self) -> bool {
        match self {
            Self::A => true,
            account => {
                let base = crate::home();
                let codex_home = env::var_os("CODEX_HOME");
                let a = home_from(Self::A, codex_home.as_deref(), &base);
                profile_dir_available(&profile_home(account, &base), &a, current_uid())
            }
        }
    }

    // Removing a profile from the desktop must never log out an external
    // Codex process or relocate its history while it is writing.
    fn detached_path(self) -> PathBuf {
        ccx_data_dir().join(format!("removed-{}", self.label()))
    }
    pub fn detached(self) -> bool {
        self.detached_path().exists()
    }
    pub fn set_detached(self, removed: bool) -> Result<()> {
        let path = self.detached_path();
        if removed {
            fs::create_dir_all(ccx_data_dir())?;
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
        } else {
            fs::remove_file(path)?
        }
        Ok(())
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "A" => Some(Self::A),
            "B" => Some(Self::B),
            "C" => Some(Self::C),
            "D" => Some(Self::D),
            "E" => Some(Self::E),
            "F" => Some(Self::F),
            "G" => Some(Self::G),
            "H" => Some(Self::H),
            _ => None,
        }
    }
}

fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

/// Fixed isolated home for B through H. Profile A never uses this helper.
fn profile_home(account: Account, base: &Path) -> PathBuf {
    let name = match account {
        Account::B => "codex-b",
        Account::C => "codex-c",
        Account::D => "codex-d",
        Account::E => "codex-e",
        Account::F => "codex-f",
        Account::G => "codex-g",
        Account::H => "codex-h",
        Account::A => unreachable!("profile A uses CODEX_HOME or ~/.codex"),
    };
    base.join(".local").join("share").join("ccx").join(name)
}

fn expand_tilde(path: &Path, base: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    if bytes == b"~" {
        return base.to_path_buf();
    }
    if let Some(rest) = bytes.strip_prefix(b"~/") {
        return base.join(OsStr::from_bytes(rest));
    }
    path.to_path_buf()
}

fn home_from(account: Account, codex_home: Option<&OsStr>, base: &Path) -> PathBuf {
    match account {
        Account::A => match codex_home {
            Some(value) if !value.is_empty() => expand_tilde(Path::new(value), base),
            _ => base.join(".codex"),
        },
        account => profile_home(account, base),
    }
}

/// True only for an existing real directory (never a symlink) owned by `uid`
/// with mode exactly 0700 that is not the same directory as A.
fn profile_dir_available(profile: &Path, a: &Path, uid: u32) -> bool {
    if profile == a {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(profile) else {
        return false;
    };
    if !meta.file_type().is_dir() || meta.uid() != uid {
        return false;
    }
    if meta.permissions().mode() & 0o7777 != 0o700 {
        return false;
    }
    !same_dir(profile, a)
}

fn same_dir(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn ccx_data_dir() -> PathBuf {
    crate::home().join(".local").join("share").join("ccx")
}

fn selection_path() -> PathBuf {
    ccx_data_dir().join(SELECTION_FILE)
}

fn read_selection(path: &Path) -> Account {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Account::A;
    };
    if !meta.file_type().is_file() || meta.len() > SELECTION_LIMIT {
        return Account::A;
    }
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    else {
        return Account::A;
    };
    let mut buffer = [0u8; SELECTION_LIMIT as usize];
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(_) => return Account::A,
        }
    }
    std::str::from_utf8(&buffer[..filled])
        .ok()
        .and_then(Account::parse)
        .unwrap_or_default()
}

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn write_selection(path: &Path, account: Account) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("Не вдалося зберегти вибір акаунта"))?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|err| anyhow!("Не вдалося створити каталог налаштувань: {err}"))?;

    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(SELECTION_FILE);
    let temp = parent.join(format!(".{name}.{}.{sequence}.tmp", std::process::id()));

    let result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(account.label().as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();

    if let Err(err) = result {
        let _ = fs::remove_file(&temp);
        return Err(anyhow!("Не вдалося зберегти вибір акаунта: {err}"));
    }
    Ok(())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for directory in env::split_paths(&path) {
        let candidate = directory.join(name);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
            && meta.permissions().mode() & 0o111 != 0
        {
            return Some(candidate);
        }
    }
    None
}

/// Validate an existing isolated profile path without creating or modifying
/// anything. A missing path is fine because explicit login may create it.
fn check_profile(account: Account, profile: &Path, a: &Path, uid: u32) -> Result<()> {
    let label = account.label();
    if profile == a {
        bail!("Каталог профілю {label} не може збігатися з каталогом A");
    }
    match fs::symlink_metadata(profile) {
        Ok(meta) => {
            if !meta.file_type().is_dir() {
                bail!("Шлях профілю {label} має бути справжнім каталогом");
            }
            if meta.uid() != uid {
                bail!("Каталог профілю {label} належить іншому користувачу");
            }
            if same_dir(profile, a) {
                bail!("Каталог профілю {label} не може збігатися з каталогом A");
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(anyhow!(
            "Не вдалося перевірити каталог профілю {label}: {err}"
        )),
    }
}

/// Only explicit login calls this. It creates the selected isolated profile
/// with 0700 (or tightens an existing real directory we own) and verifies the
/// result before launch.
fn ensure_profile(account: Account, profile: &Path, a: &Path, uid: u32) -> Result<()> {
    let label = account.label();
    check_profile(account, profile, a, uid)?;
    match fs::symlink_metadata(profile) {
        Ok(meta) => {
            if meta.permissions().mode() & 0o7777 != 0o700 {
                fs::set_permissions(profile, fs::Permissions::from_mode(0o700))
                    .map_err(|err| anyhow!("Не вдалося обмежити права каталогу {label}: {err}"))?;
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(profile)
                .map_err(|err| anyhow!("Не вдалося створити каталог профілю {label}: {err}"))?;
            fs::set_permissions(profile, fs::Permissions::from_mode(0o700))
                .map_err(|err| anyhow!("Не вдалося встановити права каталогу {label}: {err}"))?;
        }
        Err(err) => {
            return Err(anyhow!(
                "Не вдалося перевірити каталог профілю {label}: {err}"
            ));
        }
    }
    if !profile_dir_available(profile, a, uid) {
        bail!("Каталог профілю {label} небезпечний або недоступний");
    }
    Ok(())
}

fn codex_home_env(home: &Path) -> OsString {
    let mut value = OsString::from("CODEX_HOME=");
    value.push(home);
    value
}

/// Build the Kitty invocation for the official `codex login`. The child gets
/// CODEX_HOME both through Kitty's own environment and through `env` inside
/// the new window, so even a remote Kitty instance cannot inherit A's home.
fn login_command(kitty: &Path, codex: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(kitty);
    cmd.arg("--directory").arg(home).arg("env");
    for name in ISOLATED_ENV_OVERRIDES {
        cmd.arg("-u").arg(name);
        cmd.env_remove(name);
    }
    cmd.arg(codex_home_env(home))
        .arg(codex)
        .arg("login")
        .env("CODEX_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Explicitly create the selected profile (B through H) and start the official
/// `codex login` in Kitty. Profile A is rejected. This is the only place that
/// creates isolated profiles; nothing logs in automatically.
pub fn login(account: Account) -> Result<()> {
    if account == Account::A {
        bail!("Вхід для профілю A не підтримується");
    }
    let base = crate::home();
    let profile = profile_home(account, &base);
    let a = home_from(Account::A, env::var_os("CODEX_HOME").as_deref(), &base);
    let uid = current_uid();

    check_profile(account, &profile, &a, uid)?;
    let kitty = find_on_path("kitty").ok_or_else(|| anyhow!("kitty не знайдено"))?;
    let codex = find_on_path("codex").ok_or_else(|| anyhow!("codex не знайдено"))?;
    ensure_profile(account, &profile, &a, uid)?;

    let mut cmd = login_command(&kitty, &codex, &profile);
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| anyhow!("Не вдалося запустити вхід через kitty: {err}"))?;
    // Reap the Kitty client in a detached helper so login returns at once
    // without leaving a zombie behind.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn mode_of(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn account_defaults_labels_indices_and_parse() {
        assert_eq!(Account::default(), Account::A);
        assert_eq!(
            Account::ALL,
            [
                Account::A,
                Account::B,
                Account::C,
                Account::D,
                Account::E,
                Account::F,
                Account::G,
                Account::H,
            ]
        );
        let labels = ["A", "B", "C", "D", "E", "F", "G", "H"];
        for (index, account) in Account::ALL.into_iter().enumerate() {
            assert_eq!(account.index(), index);
            assert_eq!(account.label(), labels[index]);
            assert_eq!(Account::parse(account.label()), Some(account));
            assert_eq!(
                Account::parse(&format!(" {}\n", account.label())),
                Some(account)
            );
        }
        assert_eq!(Account::A.index(), 0);
        assert_eq!(Account::H.index(), 7);
        for invalid in ["I", "b", "", "AA", "1"] {
            assert_eq!(Account::parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn home_a_preserves_codex_home_and_tilde_rules() {
        let base = Path::new("/home/tester");
        assert_eq!(
            home_from(Account::A, Some(OsStr::new("/custom/codex")), base),
            PathBuf::from("/custom/codex")
        );
        assert_eq!(
            home_from(Account::A, Some(OsStr::new("~/rel")), base),
            base.join("rel")
        );
        assert_eq!(
            home_from(Account::A, Some(OsStr::new("~")), base),
            base.to_path_buf()
        );
        assert_eq!(
            home_from(Account::A, Some(OsStr::new("")), base),
            base.join(".codex")
        );
        assert_eq!(home_from(Account::A, None, base), base.join(".codex"));
    }

    #[test]
    fn isolated_homes_are_fixed_and_ignore_codex_home() {
        let base = Path::new("/home/tester");
        let mut homes = Vec::new();
        for account in Account::ALL.into_iter().skip(1) {
            let expected = base
                .join(".local/share/ccx")
                .join(format!("codex-{}", account.label().to_ascii_lowercase()));
            assert_eq!(
                home_from(account, Some(OsStr::new("/custom/codex")), base),
                expected
            );
            assert_eq!(home_from(account, None, base), expected);
            assert_eq!(profile_home(account, base), expected);
            homes.push(expected);
        }
        homes.sort();
        homes.dedup();
        assert_eq!(homes.len(), 7);
    }

    #[test]
    fn profile_availability_requires_existing_real_private_directory() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let uid = current_uid();
        let a = base.join(".codex");
        let b = profile_home(Account::B, base);

        // Missing directory is unavailable and must not be created.
        assert!(!profile_dir_available(&b, &a, uid));
        assert!(!b.exists());

        // A regular file is rejected.
        fs::create_dir_all(b.parent().unwrap()).unwrap();
        fs::write(&b, b"nope").unwrap();
        assert!(!profile_dir_available(&b, &a, uid));
        fs::remove_file(&b).unwrap();

        // Wrong mode is rejected.
        fs::create_dir(&b).unwrap();
        fs::set_permissions(&b, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!profile_dir_available(&b, &a, uid));
        fs::set_permissions(&b, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(profile_dir_available(&b, &a, uid));

        // A symlink to a valid directory is rejected.
        fs::remove_dir(&b).unwrap();
        symlink(base.join("elsewhere"), &b).unwrap();
        fs::create_dir(base.join("elsewhere")).unwrap();
        fs::set_permissions(base.join("elsewhere"), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!profile_dir_available(&b, &a, uid));

        // Another uid is rejected.
        fs::remove_file(&b).unwrap();
        fs::create_dir(&b).unwrap();
        fs::set_permissions(&b, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!profile_dir_available(&b, &a, uid.wrapping_add(1)));

        // Same path as A is rejected.
        assert!(!profile_dir_available(&b, &b, uid));

        // A real directory reached through a symlinked parent is still the
        // same underlying directory as A and must be rejected.
        let real_a = base.join("real-a");
        fs::create_dir_all(real_a.join("inner")).unwrap();
        fs::set_permissions(real_a.join("inner"), fs::Permissions::from_mode(0o700)).unwrap();
        let linked_root = base.join("linked-root");
        symlink(&real_a, &linked_root).unwrap();
        let alias_b = linked_root.join("inner");
        assert!(fs::symlink_metadata(&alias_b).unwrap().file_type().is_dir());
        assert!(!profile_dir_available(&alias_b, &real_a.join("inner"), uid));
    }

    #[test]
    fn every_isolated_profile_is_available_only_with_its_own_private_directory() {
        let uid = current_uid();
        for account in Account::ALL.into_iter().skip(1) {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path();
            let a = base.join(".codex");
            let home = profile_home(account, base);

            assert!(!profile_dir_available(&home, &a, uid));
            assert!(!home.exists());

            fs::create_dir_all(home.parent().unwrap()).unwrap();
            fs::create_dir(&home).unwrap();
            fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(profile_dir_available(&home, &a, uid));

            for other in Account::ALL.into_iter().skip(1) {
                if other != account {
                    let other_home = profile_home(other, base);
                    assert!(!profile_dir_available(&other_home, &a, uid));
                    assert!(!other_home.exists());
                }
            }
        }
    }

    #[test]
    fn selection_round_trips_atomically_and_defaults_to_a() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("state").join("account");

        assert_eq!(read_selection(&path), Account::A);

        for account in Account::ALL {
            write_selection(&path, account).unwrap();
            assert_eq!(read_selection(&path), account);
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                format!("{}\n", account.label())
            );
        }

        write_selection(&path, Account::A).unwrap();
        assert_eq!(read_selection(&path), Account::A);
        assert_eq!(mode_of(&path), 0o600);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "account")
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );
    }

    #[test]
    fn invalid_or_unreadable_selection_defaults_to_a() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();

        for (name, content) in [
            ("unknown", "I\n"),
            ("lower", "c\n"),
            ("empty", ""),
            ("long", "AAAAAAAAAAAAAAAAA"),
        ] {
            let path = dir.join(name);
            fs::write(&path, content).unwrap();
            assert_eq!(read_selection(&path), Account::A, "{name}");
        }

        // A directory or symlink at the selection path is not trusted.
        let directory = dir.join("dir");
        fs::create_dir(&directory).unwrap();
        assert_eq!(read_selection(&directory), Account::A);

        let target = dir.join("target");
        fs::write(&target, "B\n").unwrap();
        let link = dir.join("link");
        symlink(&target, &link).unwrap();
        assert_eq!(read_selection(&link), Account::A);
    }

    #[test]
    fn explicit_login_creates_only_the_selected_profile_with_0700() {
        let uid = current_uid();
        for account in Account::ALL.into_iter().skip(1) {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path();
            let a = base.join(".codex");
            let profile = profile_home(account, base);

            ensure_profile(account, &profile, &a, uid).unwrap();
            assert!(profile.is_dir());
            assert_eq!(mode_of(&profile), 0o700);
            assert!(!a.exists());
            for other in Account::ALL.into_iter().skip(1) {
                if other != account {
                    assert!(!profile_home(other, base).exists());
                }
            }

            // Repeated login is idempotent.
            ensure_profile(account, &profile, &a, uid).unwrap();
            assert_eq!(mode_of(&profile), 0o700);
        }
    }

    #[test]
    fn explicit_login_tightens_existing_owned_directory() {
        let uid = current_uid();
        for account in Account::ALL.into_iter().skip(1) {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path();
            let a = base.join(".codex");
            let profile = profile_home(account, base);
            fs::create_dir_all(&profile).unwrap();
            fs::set_permissions(&profile, fs::Permissions::from_mode(0o755)).unwrap();

            ensure_profile(account, &profile, &a, uid).unwrap();
            assert_eq!(mode_of(&profile), 0o700);
        }
    }

    #[test]
    fn explicit_login_refuses_symlinks_files_and_a_itself() {
        let uid = current_uid();
        for account in Account::ALL.into_iter().skip(1) {
            let temp = tempfile::tempdir().unwrap();
            let base = temp.path();
            let a = base.join("profile-a");
            fs::create_dir(&a).unwrap();
            fs::set_permissions(&a, fs::Permissions::from_mode(0o700)).unwrap();

            // The profile pointing at A's path.
            assert!(check_profile(account, &a, &a, uid).is_err());
            assert!(ensure_profile(account, &a, &a, uid).is_err());

            let profile = base.join("profile");
            let target = base.join("target");
            fs::create_dir(&target).unwrap();
            fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
            symlink(&target, &profile).unwrap();
            assert!(check_profile(account, &profile, &a, uid).is_err());
            assert!(ensure_profile(account, &profile, &a, uid).is_err());
            assert!(
                fs::symlink_metadata(&profile)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );

            let file = base.join("profile-file");
            fs::write(&file, b"x").unwrap();
            assert!(check_profile(account, &file, &a, uid).is_err());
            assert!(ensure_profile(account, &file, &a, uid).is_err());
        }
    }

    #[test]
    fn login_rejects_profile_a() {
        let err = login(Account::A).unwrap_err();
        assert!(err.to_string().contains('A'));
    }

    #[test]
    fn login_command_runs_official_login_with_explicit_profile_home() {
        for account in Account::ALL.into_iter().skip(1) {
            let home = PathBuf::from(format!(
                "/home/tester/.local/share/ccx/codex-{}",
                account.label().to_ascii_lowercase()
            ));
            let cmd = login_command(
                Path::new("/usr/bin/kitty"),
                Path::new("/usr/bin/codex"),
                &home,
            );
            let expected_home_arg = format!("CODEX_HOME={}", home.display());

            let args: Vec<&OsStr> = cmd.get_args().collect();
            assert_eq!(
                args,
                vec![
                    OsStr::new("--directory"),
                    home.as_os_str(),
                    OsStr::new("env"),
                    OsStr::new("-u"),
                    OsStr::new("CODEX_API_KEY"),
                    OsStr::new("-u"),
                    OsStr::new("CODEX_ACCESS_TOKEN"),
                    OsStr::new("-u"),
                    OsStr::new("OPENAI_API_KEY"),
                    OsStr::new(&expected_home_arg),
                    OsStr::new("/usr/bin/codex"),
                    OsStr::new("login"),
                ]
            );
            // `get_envs()` yields the same key/value entries in sorted key
            // order, so compare the complete set in an order-independent form.
            let mut actual: Vec<(OsString, Option<OsString>)> = cmd
                .get_envs()
                .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
                .collect();
            actual.sort_by(|left, right| left.0.cmp(&right.0));
            let mut expected: Vec<(OsString, Option<OsString>)> = vec![
                (OsString::from("CODEX_API_KEY"), None),
                (OsString::from("CODEX_ACCESS_TOKEN"), None),
                (OsString::from("OPENAI_API_KEY"), None),
                (
                    OsString::from("CODEX_HOME"),
                    Some(home.as_os_str().to_os_string()),
                ),
            ];
            expected.sort_by(|left, right| left.0.cmp(&right.0));
            assert_eq!(actual, expected, "{}", account.label());
        }
    }

    #[test]
    fn login_env_value_survives_non_utf8_paths() {
        use std::os::unix::ffi::OsStringExt;
        let home = PathBuf::from(OsString::from_vec(b"/tmp/pro\xffile/codex-b".to_vec()));
        let value = codex_home_env(&home);
        let mut expected = OsString::from("CODEX_HOME=");
        expected.push(&home);
        assert_eq!(value, expected);
    }
}
