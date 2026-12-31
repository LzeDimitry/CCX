use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const ORBIT_DEFAULT: [usize; 7] = [3, 1, 3, 1, 1, 2, 3];
const ORBIT_RANGES: [usize; 7] = [6, 4, 4, 2, 2, 3, 6];
const ORBIT_MAP_DEFAULT: usize = 3;

pub struct Settings {
    data: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

impl Settings {
    pub fn new() -> Self {
        Self::from_path(&config_path())
    }

    fn from_path(path: &Path) -> Self {
        Self {
            data: load_from(path),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        Self { data: defaults() }
    }

    pub fn get(&self) -> &Value {
        &self.data
    }

    pub fn set(&mut self, key: &str, v: Value) {
        if apply_setting(&mut self.data, key, &v) {
            let _ = atomic_write(&config_path(), &self.data);
        }
    }
}

fn defaults() -> Value {
    json!({ "paused": false })
}

fn apply_setting(data: &mut Value, key: &str, value: &Value) -> bool {
    if key != "paused" {
        return false;
    }
    let Some(flag) = value.as_bool() else {
        return false;
    };
    if data.as_object().is_none() {
        *data = defaults();
    }
    let Some(object) = data.as_object_mut() else {
        return false;
    };
    object.insert("paused".to_string(), json!(flag));
    true
}

fn load_from(path: &Path) -> Value {
    let Some(mut data) = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
    else {
        return defaults();
    };
    let paused = data.get("paused").and_then(Value::as_bool).unwrap_or(false);
    if let Some(object) = data.as_object_mut() {
        object.insert("paused".to_string(), json!(paused));
    }
    data
}

fn base_dir(env: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(env) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => crate::home().join(fallback),
    }
}

fn config_path() -> PathBuf {
    base_dir("XDG_CONFIG_HOME", ".config")
        .join("ccx")
        .join("motion.json")
}

fn orbit_path() -> PathBuf {
    config_path().with_file_name("orbit.json")
}

fn atomic_write(path: &Path, data: &Value) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("settings");
    let tmp = parent.join(format!(".{}.{}.tmp", name, uuid::Uuid::new_v4()));
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn orbit_value(value: &Value) -> Option<[usize; 7]> {
    let items = value.as_array()?;
    let mut out = [0usize; 7];
    match items.len() {
        6 => {
            for (slot, item) in out.iter_mut().zip(items) {
                *slot = usize::try_from(item.as_u64()?).ok()?;
            }
            if out[0] == 4 {
                out[0] = 3;
            }
            out[6] = ORBIT_MAP_DEFAULT;
        }
        7 => {
            for (slot, item) in out.iter_mut().zip(items) {
                *slot = usize::try_from(item.as_u64()?).ok()?;
            }
        }
        _ => return None,
    }
    if out
        .iter()
        .zip(ORBIT_RANGES)
        .any(|(value, max)| *value >= max)
    {
        return None;
    }
    Some(out)
}

fn orbit_load_from(path: &Path) -> [usize; 7] {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| orbit_value(&value))
        .unwrap_or(ORBIT_DEFAULT)
}

fn orbit_save_to(path: &Path, knobs: &[usize; 7]) -> io::Result<()> {
    if knobs
        .iter()
        .zip(ORBIT_RANGES)
        .any(|(value, max)| *value >= max)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "orbit setting out of range",
        ));
    }
    atomic_write(path, &json!(knobs))
}

pub(crate) fn orbit_load() -> [usize; 7] {
    orbit_load_from(&orbit_path())
}

pub(crate) fn orbit_save(knobs: &[usize; 7]) -> io::Result<()> {
    orbit_save_to(&orbit_path(), knobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn legacy_motion() -> Value {
        json!({
            "scene": 4,
            "paused": true,
            "split": true,
            "planner": false,
            "backdrop": true,
            "start": [1, 2],
            "focus": [9],
            "duration": 1.6,
            "delay": 60,
            "unknown_legacy": {"keep": [1, "two", null]},
            "another_old_key": "still here"
        })
    }

    #[test]
    fn six_element_orbit_migrates_but_seven_element_keeps_sakura() {
        assert_eq!(
            orbit_value(&json!([4, 1, 3, 1, 1, 2])),
            Some([3, 1, 3, 1, 1, 2, 3])
        );
        assert_eq!(
            orbit_value(&json!([3, 1, 3, 1, 1, 2])),
            Some([3, 1, 3, 1, 1, 2, 3])
        );
        assert_eq!(
            orbit_value(&json!([4, 1, 3, 1, 1, 2, 3])),
            Some([4, 1, 3, 1, 1, 2, 3])
        );
        assert_eq!(
            orbit_value(&json!([5, 3, 3, 1, 1, 2, 5])),
            Some([5, 3, 3, 1, 1, 2, 5])
        );
    }

    #[test]
    fn invalid_orbit_data_falls_back_without_panicking() {
        for bad in [
            json!([]),
            json!([3, 1, 3, 1, 1]),
            json!([3, 1, 3, 1, 1, 2, 3, 0]),
            json!([6, 0, 0, 0, 0, 0, 0]),
            json!([0, 4, 0, 0, 0, 0, 0]),
            json!([0, 0, 0, 0, 0, 0, 6]),
            json!([-1, 0, 0, 0, 0, 0, 0]),
            json!([0, 0, 0, 0, 0, 0, 0.5]),
            json!({"scene": 0}),
            json!("not an orbit"),
            json!(null),
        ] {
            assert_eq!(orbit_value(&bad), None);
        }
    }

    #[test]
    fn orbit_roundtrip_and_fallback_use_synthetic_tempdir() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ccx/orbit.json");
        let knobs = [4, 3, 2, 1, 0, 2, 5];
        orbit_save_to(&path, &knobs).unwrap();
        assert_eq!(orbit_load_from(&path), knobs);
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

        assert!(orbit_save_to(&path, &[6, 0, 0, 0, 0, 0, 0]).is_err());
        assert_eq!(orbit_load_from(&path), knobs);
        fs::write(&path, b"not json").unwrap();
        assert_eq!(orbit_load_from(&path), ORBIT_DEFAULT);
    }

    #[test]
    fn initial_load_preserves_bool_and_unknown_legacy_fields_without_rewrite() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ccx/motion.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let legacy = legacy_motion();
        let raw = serde_json::to_vec(&legacy).unwrap();
        fs::write(&path, &raw).unwrap();
        #[cfg(unix)]
        set_mode(&path, 0o644);
        let loaded = load_from(&path);
        assert_eq!(loaded, legacy);
        assert_eq!(fs::read(&path).unwrap(), raw);
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o644);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

        fs::write(&path, br#"{"paused": "yes", "scene": 4, "unknown": 7}"#).unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded["paused"], json!(false));
        assert_eq!(loaded["scene"], json!(4));
        assert_eq!(loaded["unknown"], json!(7));

        fs::write(&path, b"[1, 2, 3]").unwrap();
        let loaded = load_from(&path);
        assert_eq!(loaded, defaults());
        assert_eq!(loaded, json!({"paused": false}));
    }

    #[test]
    fn updating_paused_preserves_legacy_keys_and_writes_privately() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ccx/motion.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let legacy = legacy_motion();
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        let mut data = load_from(&path);
        assert!(apply_setting(&mut data, "paused", &json!(false)));
        atomic_write(&path, &data).unwrap();

        let stored: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored["paused"], json!(false));
        for key in [
            "scene",
            "split",
            "planner",
            "backdrop",
            "start",
            "focus",
            "duration",
            "delay",
            "unknown_legacy",
            "another_old_key",
        ] {
            assert_eq!(stored[key], legacy[key], "legacy key {key} changed");
        }
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

        assert!(!apply_setting(&mut data, "paused", &json!("yes")));
        assert!(!apply_setting(&mut data, "split", &json!(false)));
        assert_eq!(data["paused"], json!(false));
    }

    #[test]
    fn fixture_and_default_start_unpaused() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing/motion.json");
        // `Settings::new`/`Default` use this same loader with `config_path()`;
        // a missing synthetic path verifies default startup without reading
        // the real user configuration.
        assert_eq!(
            Settings::from_path(&missing).get(),
            &json!({"paused": false})
        );
        assert_eq!(Settings::fixture().get(), &json!({"paused": false}));
    }
}
