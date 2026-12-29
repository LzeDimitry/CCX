//! Encrypted planner vault, compatible with the Python CCX vault format.
//!
//! The SQLite table stores one BLOB: a 24-byte XSalsa20 nonce followed by the
//! NaCl secretbox ciphertext (16-byte Poly1305 MAC prefix and payload).  The
//! 32-byte key is hex-encoded in Secret Service under `service=ccx.planner.v1`
//! and `username=<resolved vault path>`.

use std::env;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use crypto_secretbox::aead::{Aead, KeyInit};
use crypto_secretbox::{Nonce, XSalsa20Poly1305};
use rand::RngCore;
use rand::rngs::OsRng;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;

const SERVICE: &str = "ccx.planner.v1";
const KEY_SIZE: usize = 32;
const NONCE_SIZE: usize = 24;
const TAG_SIZE: usize = 16;

const SELECT_SQL: &str = "SELECT body FROM vault WHERE id=1";
const CREATE_SQL: &str =
    "CREATE TABLE IF NOT EXISTS vault(id INTEGER PRIMARY KEY CHECK(id=1),body BLOB NOT NULL)";
const INSERT_SQL: &str = "INSERT OR REPLACE INTO vault VALUES(1,?)";

/// One encrypted planner record.  `Vault` is cheap to call from a refresh
/// thread: each `read`/`change` opens its own short-lived SQLite connection.
pub struct Vault {
    path: PathBuf,
    key: Mutex<Option<[u8; KEY_SIZE]>>,
}

impl Vault {
    /// Open the default planner vault under `$XDG_DATA_HOME/ccx` (or
    /// `~/.local/share/ccx`).
    pub fn new() -> Self {
        Self {
            path: default_path(),
            key: Mutex::new(None),
        }
    }

    /// Open a custom path using Secret Service for its key.
    pub fn with_path(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            key: Mutex::new(None),
        }
    }

    /// Open a custom path with an explicit 32-byte key.  This bypasses Secret
    /// Service, which is useful for fixture tests and embedded callers.
    pub fn with_key(path: impl AsRef<Path>, key: [u8; KEY_SIZE]) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            key: Mutex::new(Some(key)),
        }
    }

    /// The path of the SQLite vault file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read and decrypt the planner record.  A missing database, or a
    /// database with no row yet, yields the empty planner shape.
    pub fn read(&self) -> Result<Value> {
        if !self.path.exists() {
            return Ok(empty_vault());
        }

        let connection = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("could not open planner vault {}", self.path.display()))?;
        connection
            .busy_timeout(Duration::from_millis(500))
            .context("could not configure planner vault timeout")?;

        let body = connection
            .query_row(SELECT_SQL, [], |row| row.get::<_, Vec<u8>>(0))
            .optional()
            .context("could not read planner vault")?;

        let Some(body) = body else {
            return Ok(empty_vault());
        };
        let key = self.key(false)?;
        let plaintext = decrypt(&key, &body)?;
        parse_plaintext(&plaintext)
    }

    /// Atomically load, mutate and re-encrypt the planner record.
    ///
    /// The read and write happen inside `BEGIN IMMEDIATE`, so concurrent
    /// editors cannot lose each other's changes.  If `edit` panics or any
    /// step fails, the transaction is rolled back.
    pub fn change<F: FnOnce(&mut Value)>(&self, edit: F) -> Result<Value> {
        ensure_parent(&self.path)?;
        prepare_vault_file(&self.path)?;

        let mut connection = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("could not open planner vault {}", self.path.display()))?;
        connection
            .busy_timeout(Duration::from_millis(2000))
            .context("could not configure planner vault timeout")?;
        connection
            .execute_batch(CREATE_SQL)
            .context("could not prepare planner vault")?;

        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .context("could not begin planner vault transaction")?;

        let body = transaction
            .query_row(SELECT_SQL, [], |row| row.get::<_, Vec<u8>>(0))
            .optional()
            .context("could not read planner vault")?;

        let mut data = match body {
            Some(body) => {
                // An existing record must decrypt with an existing key.  Never
                // silently replace a key that cannot decrypt legacy data.
                let key = self.key(false)?;
                let plaintext = decrypt(&key, &body)?;
                parse_plaintext(&plaintext)?
            }
            None => empty_vault(),
        };

        edit(&mut data);

        let payload = serde_json::to_vec(&data).context("could not encode planner vault")?;
        let key = self.key(true)?;
        let blob = seal(&key, &payload)?;

        transaction
            .execute(INSERT_SQL, params![blob])
            .context("could not write planner vault")?;
        transaction
            .commit()
            .context("could not commit planner vault")?;
        Ok(data)
    }

    fn key(&self, create: bool) -> Result<[u8; KEY_SIZE]> {
        let mut cached = self
            .key
            .lock()
            .map_err(|_| anyhow!("planner key state is unavailable"))?;
        if let Some(key) = *cached {
            return Ok(key);
        }

        let user = key_username(&self.path)?;
        let key = if create {
            load_or_create_secret(&user)?
        } else {
            load_existing_secret(&user)?
        };
        *cached = Some(key);
        Ok(key)
    }
}

impl Default for Vault {
    fn default() -> Self {
        Self::new()
    }
}

fn default_path() -> PathBuf {
    let base = env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::home().join(".local/share"));
    base.join("ccx").join("planner.sqlite")
}

fn empty_vault() -> Value {
    let mut object = serde_json::Map::new();
    object.insert("items".to_string(), Value::Array(Vec::new()));
    object.insert("history".to_string(), Value::Array(Vec::new()));
    Value::Object(object)
}

fn parse_plaintext(plaintext: &[u8]) -> Result<Value> {
    serde_json::from_slice(plaintext).context("planner vault does not contain valid JSON")
}

/// Match Python's `Path.mkdir(mode=0o700, parents=True, exist_ok=True)`:
/// missing ancestors get the default mode, while the final parent (`ccx`) is
/// created as 0700.
fn ensure_parent(path: &Path) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() || parent.is_dir() {
        return Ok(());
    }
    if !parent.exists() {
        if let Some(grandparent) = parent.parent()
            && !grandparent.as_os_str().is_empty()
            && !grandparent.exists()
        {
            fs::create_dir_all(grandparent).with_context(|| {
                format!(
                    "could not create planner directory {}",
                    grandparent.display()
                )
            })?;
        }
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        match builder.create(parent) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && parent.is_dir() => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("could not create planner directory {}", parent.display())
                });
            }
        }
    }
    if !parent.is_dir() {
        bail!("planner directory is not a directory: {}", parent.display());
    }
    Ok(())
}

/// Match `os.open(path, O_CREAT|O_RDWR|O_NOFOLLOW, 0o600)` followed by
/// `fchmod(fd, 0o600)`.
fn prepare_vault_file(path: &Path) -> Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("could not create planner vault {}", path.display()))?;
    file.set_permissions(Permissions::from_mode(0o600))
        .with_context(|| format!("could not secure planner vault {}", path.display()))?;
    Ok(())
}

/// Python keyring resolves `Path.resolve()` before passing the username to
/// Secret Service.  `change` creates the file before asking for a key, so the
/// fully resolved path is the canonical legacy-compatible username.
fn key_username(path: &Path) -> Result<String> {
    let resolved = fs::canonicalize(path)
        .with_context(|| format!("could not resolve planner vault path {}", path.display()))?;
    resolved
        .into_os_string()
        .into_string()
        .map_err(|_| anyhow!("planner vault path is not valid UTF-8"))
}

fn lookup_secret(user: &str) -> Result<Option<[u8; KEY_SIZE]>> {
    let output = Command::new("secret-tool")
        .env("LC_ALL", "C")
        .arg("lookup")
        .arg("service")
        .arg(SERVICE)
        .arg("username")
        .arg(user)
        .stdin(Stdio::null())
        .output()
        .context("could not run secret-tool")?;

    if output.status.success() {
        let key =
            decode_secret(&output.stdout).context("planner key in Secret Service is invalid")?;
        return Ok(Some(key));
    }
    if is_missing_secret(&output) {
        return Ok(None);
    }
    bail!("could not look up planner key in Secret Service")
}

fn is_missing_secret(output: &Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    output.status.code() == Some(1)
        && ((stderr.is_empty() && stdout.is_empty()) || stderr.contains("Could not find secret"))
}

fn store_secret(user: &str, encoded: &str) -> Result<()> {
    let mut child = Command::new("secret-tool")
        .arg("store")
        .arg("--label=ccx.planner.v1")
        .arg("service")
        .arg(SERVICE)
        .arg("username")
        .arg(user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not run secret-tool")?;

    let stdin = child.stdin.take();
    let Some(mut stdin) = stdin else {
        let _ = child.wait();
        bail!("could not open secret-tool stdin");
    };
    // The secret is only ever sent through stdin, never through argv.
    let write_result = stdin
        .write_all(encoded.as_bytes())
        .and_then(|()| stdin.flush());
    drop(stdin); // closes the pipe so secret-tool sees EOF

    let output = child
        .wait_with_output()
        .context("could not wait for secret-tool")?;
    write_result.map_err(|_| anyhow!("could not send planner key to Secret Service"))?;
    if !output.status.success() {
        bail!("could not store planner key in Secret Service");
    }
    Ok(())
}

fn load_existing_secret(user: &str) -> Result<[u8; KEY_SIZE]> {
    lookup_secret(user)?.ok_or_else(|| anyhow!("missing planner key"))
}

fn load_or_create_secret(user: &str) -> Result<[u8; KEY_SIZE]> {
    if let Some(key) = lookup_secret(user)? {
        return Ok(key);
    }

    let mut key = [0u8; KEY_SIZE];
    let mut rng = OsRng;
    rng.fill_bytes(&mut key);
    let encoded = encode_secret(&key);
    store_secret(user, &encoded)?;

    match lookup_secret(user)? {
        Some(stored) if stored == key => Ok(key),
        _ => bail!("could not verify planner key in Secret Service"),
    }
}

fn encode_secret(key: &[u8; KEY_SIZE]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(KEY_SIZE * 2);
    for &byte in key {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

/// Python uses `bytes.fromhex`, which ignores ASCII whitespace.  secret-tool
/// also terminates lookup output with a newline, so tolerate that as well.
fn decode_secret(raw: &[u8]) -> Result<[u8; KEY_SIZE]> {
    let digits: Vec<u8> = raw
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if digits.len() != KEY_SIZE * 2 {
        bail!("planner key must be 32 hex-encoded bytes");
    }

    let mut key = [0u8; KEY_SIZE];
    for (index, pair) in digits.as_chunks::<2>().0.iter().enumerate() {
        let high =
            hex_nibble(pair[0]).ok_or_else(|| anyhow!("planner key is not valid hexadecimal"))?;
        let low =
            hex_nibble(pair[1]).ok_or_else(|| anyhow!("planner key is not valid hexadecimal"))?;
        key[index] = (high << 4) | low;
    }
    Ok(key)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn cipher(key: &[u8; KEY_SIZE]) -> Result<XSalsa20Poly1305> {
    XSalsa20Poly1305::new_from_slice(key).map_err(|_| anyhow!("invalid planner key"))
}

/// Produce `nonce || MAC || ciphertext`, matching PyNaCl's `SecretBox.encrypt`.
fn encrypt_with_nonce(
    key: &[u8; KEY_SIZE],
    nonce: &[u8; NONCE_SIZE],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = cipher(key)?;
    let mut blob = Vec::with_capacity(NONCE_SIZE + TAG_SIZE + plaintext.len());
    blob.extend_from_slice(nonce);
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(nonce), plaintext)
        .map_err(|_| anyhow!("could not encrypt planner vault"))?;
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

fn seal(key: &[u8; KEY_SIZE], plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE_SIZE];
    let mut rng = OsRng;
    rng.fill_bytes(&mut nonce);
    encrypt_with_nonce(key, &nonce, plaintext)
}

fn decrypt(key: &[u8; KEY_SIZE], blob: &[u8]) -> Result<Vec<u8>> {
    if blob.len() < NONCE_SIZE + TAG_SIZE {
        bail!("planner vault ciphertext is truncated");
    }
    let (nonce, ciphertext) = blob.split_at(NONCE_SIZE);
    let cipher = cipher(key)?;
    cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| anyhow!("could not decrypt planner vault"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, params};
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::tempdir;

    const TEST_KEY: [u8; KEY_SIZE] = [0x42; KEY_SIZE];

    fn stored_blob(path: &Path) -> Vec<u8> {
        let connection = Connection::open(path).unwrap();
        connection
            .query_row(SELECT_SQL, [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn missing_vault_reads_default_without_creating_file_or_using_secret_tool() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("state").join("planner.sqlite");
        let vault = Vault::with_path(&path);

        assert_eq!(vault.read().unwrap(), empty_vault());
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn existing_database_with_no_row_reads_default_without_a_key() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        {
            let connection = Connection::open(&path).unwrap();
            connection.execute_batch(CREATE_SQL).unwrap();
        }

        let vault = Vault::with_path(&path);
        assert_eq!(vault.read().unwrap(), empty_vault());
    }

    #[test]
    fn existing_non_vault_database_fails_read_but_change_creates_schema() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        {
            let connection = Connection::open(&path).unwrap();
            connection.execute_batch("CREATE TABLE other(x)").unwrap();
        }

        let vault = Vault::with_key(&path, TEST_KEY);
        assert!(vault.read().is_err());

        let data = vault
            .change(|data| {
                data["items"] = json!([{"id": "x"}]);
            })
            .unwrap();
        assert_eq!(vault.read().unwrap(), data);
    }

    #[test]
    fn change_roundtrips_preserves_fields_and_encrypts_compact_utf8_json() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("ccx").join("planner.sqlite");
        let vault = Vault::with_key(&path, TEST_KEY);

        let data = vault
            .change(|data| {
                assert_eq!(&*data, &empty_vault());
                data["items"] = json!([{
                    "id": "a",
                    "text": "Привіт",
                    "state": 0,
                    "priority": false,
                    "section": 1,
                    "at": 1700000000.25,
                    "link": null,
                    "extra": {"tags": ["x", 2, true]}
                }]);
                data["history"] = json!([{
                    "q": "питання",
                    "a": "відповідь",
                    "custom": [1, 2, 3]
                }]);
                data["unknown_top"] = json!({"kept": true});
            })
            .unwrap();

        assert_eq!(data["items"][0]["extra"]["tags"][1], json!(2));
        assert_eq!(data["unknown_top"]["kept"], json!(true));
        assert_eq!(vault.read().unwrap(), data);
        assert_eq!(Vault::with_key(&path, TEST_KEY).read().unwrap(), data);

        let blob = stored_blob(&path);
        let plaintext = decrypt(&TEST_KEY, &blob).unwrap();
        assert_eq!(plaintext, serde_json::to_vec(&data).unwrap());
        let rendered = String::from_utf8(plaintext).unwrap();
        assert!(rendered.contains("Привіт"));
        assert!(!rendered.contains("\\u"));
        assert!(!rendered.contains(": "));

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    #[test]
    fn legacy_fixture_is_decrypted_and_rewritten_with_unknown_fields() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        // Generated independently with Python PyNaCl SecretBox on synthetic JSON.
        let key = TEST_KEY;
        let blob = [
            90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90, 90,
            90, 90, 236, 253, 230, 157, 221, 206, 227, 65, 117, 45, 253, 247, 42, 154, 120, 11,
            253, 179, 213, 90, 118, 178, 118, 180, 121, 236, 56, 176, 228, 179, 10, 71, 40, 31, 18,
            134, 43, 5, 188, 125, 90, 237, 6, 148, 135, 83, 25, 249, 152, 2, 158, 41, 3, 50, 243,
            238, 253, 3, 84, 185, 144, 189, 167, 160, 214, 91, 24, 10, 29, 95, 244, 28, 102, 40,
            220, 92, 187, 109, 75, 33, 60, 132, 253, 134, 123, 24, 181, 99, 251, 169, 179, 247, 54,
            252, 140, 49, 189, 134, 164, 187, 38, 167, 182, 69, 60, 67, 247, 26, 234, 29, 84, 131,
            229, 228, 247, 51, 168, 197, 249, 86, 21, 243, 78, 109, 170, 168, 82, 35, 33, 53, 56,
            157, 36, 192, 32, 44, 55, 66, 184, 199, 56, 166, 20, 58, 38, 81, 209, 17, 18, 8, 38,
            192, 78, 18, 43, 231, 135, 114, 166, 143, 151, 176, 134, 77, 18, 236, 172, 63, 221, 89,
            227, 65, 236, 143, 76, 14, 101, 94, 2, 251, 79, 202, 237, 120, 140, 4, 133, 173, 139,
            106, 236, 105, 28, 70, 100, 182, 31, 59, 150, 102, 223, 0, 41, 255, 173, 9, 146, 183,
            232, 235, 195, 43, 199, 231, 140, 19, 66, 19, 90, 10, 224, 67, 231, 129, 35, 33, 1,
            150, 157, 165, 105, 174, 109, 104, 85, 25, 8, 211,
        ]
        .to_vec();
        let blob: Vec<u8> = blob;

        {
            let connection = Connection::open(&path).unwrap();
            connection.execute_batch(CREATE_SQL).unwrap();
            connection.execute(INSERT_SQL, params![blob]).unwrap();
        }

        let vault = Vault::with_key(&path, key);
        let loaded = vault.read().unwrap();
        assert_eq!(loaded["items"][0]["text"], json!("Привіт"));
        assert_eq!(loaded["items"][0]["link"], Value::Null);
        assert_eq!(loaded["history"][0]["custom"], json!([1, null, true]));
        assert_eq!(loaded["unknown"]["nested"]["flag"], json!(true));

        let edited = vault
            .change(|data| {
                data["items"][0]["text"] = json!("Оновлено");
                data["history"][0]["custom"][1] = json!("змінено");
                data["new_field"] = json!(42);
            })
            .unwrap();

        assert_eq!(edited["new_field"], json!(42));
        assert_eq!(edited["unknown"]["nested"]["flag"], json!(true));
        assert_eq!(edited["items"][0]["id"], json!("legacy"));
        assert_eq!(edited["history"][0]["custom"][1], json!("змінено"));

        let stored = stored_blob(&path);
        assert!(stored.len() > NONCE_SIZE + TAG_SIZE);
        let decrypted = decrypt(&key, &stored).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&decrypted).unwrap(), edited);
    }

    #[test]
    fn blob_is_nonce_prefixed_and_mac_authenticated() {
        let key = [0x11; KEY_SIZE];
        let nonce = [0x22; NONCE_SIZE];
        let message: &[u8] = br#"{"items":[],"history":[]}"#;

        let blob = encrypt_with_nonce(&key, &nonce, message).unwrap();
        assert_eq!(&blob[..NONCE_SIZE], &nonce[..]);
        assert_eq!(blob.len(), NONCE_SIZE + TAG_SIZE + message.len());
        assert_eq!(decrypt(&key, &blob).unwrap(), message.to_vec());

        let empty = encrypt_with_nonce(&key, &nonce, b"").unwrap();
        assert_eq!(empty.len(), NONCE_SIZE + TAG_SIZE);
        assert!(decrypt(&key, &empty).unwrap().is_empty());

        let mut bad_nonce = blob.clone();
        bad_nonce[0] ^= 0x80;
        assert!(decrypt(&key, &bad_nonce).is_err());

        let mut bad_mac = blob.clone();
        bad_mac[NONCE_SIZE] ^= 0x80;
        assert!(decrypt(&key, &bad_mac).is_err());

        let mut bad_payload = blob.clone();
        *bad_payload.last_mut().unwrap() ^= 0x80;
        assert!(decrypt(&key, &bad_payload).is_err());

        assert!(decrypt(&key, &blob[..NONCE_SIZE + TAG_SIZE - 1]).is_err());

        let mut wrong_key = key;
        wrong_key[0] ^= 0x01;
        assert!(decrypt(&wrong_key, &blob).is_err());
    }

    #[test]
    fn secret_hex_roundtrip_and_validation() {
        let mut key = [0u8; KEY_SIZE];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = (index as u8).wrapping_mul(7) ^ 0xa5;
        }

        let encoded = encode_secret(&key);
        assert_eq!(encoded.len(), KEY_SIZE * 2);
        assert_eq!(decode_secret(encoded.as_bytes()).unwrap(), key);
        assert_eq!(
            decode_secret(encoded.to_uppercase().as_bytes()).unwrap(),
            key
        );
        assert_eq!(
            decode_secret(format!("  {encoded}\n").as_bytes()).unwrap(),
            key
        );

        assert!(decode_secret(b"").is_err());
        assert!(decode_secret(&encoded.as_bytes()[..63]).is_err());
        assert!(decode_secret(format!("{encoded}0").as_bytes()).is_err());
        let mut invalid = encoded.into_bytes();
        invalid[0] = b'g';
        assert!(decode_secret(&invalid).is_err());
    }

    #[test]
    fn wrong_key_fails_without_running_edit_or_changing_ciphertext() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        let good = Vault::with_key(&path, TEST_KEY);
        let initial = good
            .change(|data| {
                data["items"] = json!([{"id": "keep"}]);
            })
            .unwrap();
        let before = stored_blob(&path);

        let mut wrong_key = TEST_KEY;
        wrong_key[0] ^= 0xff;
        let bad = Vault::with_key(&path, wrong_key);
        let ran = AtomicBool::new(false);
        let result = bad.change(|_| {
            ran.store(true, Ordering::SeqCst);
        });

        assert!(result.is_err());
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(stored_blob(&path), before);
        assert!(bad.read().is_err());
        assert_eq!(good.read().unwrap(), initial);
    }

    #[test]
    fn panicking_edit_rolls_back_and_leaves_vault_usable() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        let vault = Vault::with_key(&path, TEST_KEY);
        let initial = vault
            .change(|data| {
                data["items"] = json!([{"id": "one"}]);
            })
            .unwrap();
        let before = stored_blob(&path);

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let _ = vault.change(|data| {
                data["items"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id": "two"}));
                panic!("edit failed");
            });
        }));

        assert!(outcome.is_err());
        assert_eq!(stored_blob(&path), before);
        assert_eq!(vault.read().unwrap(), initial);

        let after = vault
            .change(|data| {
                data["items"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id": "three"}));
            })
            .unwrap();
        assert_eq!(after["items"].as_array().unwrap().len(), 2);
        assert_eq!(vault.read().unwrap(), after);
    }

    #[test]
    fn concurrent_changes_are_serialized_by_the_transaction() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("planner.sqlite");
        let first = Vault::with_key(&path, TEST_KEY);
        first
            .change(|data| {
                data["count"] = json!(0);
            })
            .unwrap();
        let second = Vault::with_key(&path, TEST_KEY);

        std::thread::scope(|scope| {
            for vault in [&first, &second] {
                scope.spawn(move || {
                    for _ in 0..10 {
                        vault
                            .change(|data| {
                                let count = data["count"].as_i64().unwrap_or(0);
                                data["count"] = json!(count + 1);
                            })
                            .unwrap();
                    }
                });
            }
        });

        assert_eq!(first.read().unwrap()["count"], json!(20));
    }
}
