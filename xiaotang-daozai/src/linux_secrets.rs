//! Linux 凭据安全存储：优先使用运行中的 Freedesktop Secret Service（Ubuntu 24.04 GNOME Keyring / KWallet）；
//! 若当前会话未运行钥匙串服务（如极简桌面、无头环境或自动化测试），自动回退到用户独占（0600）本机凭据库，绝不阻塞挂起。

#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Mutex;

static VAULT_LOCK: Mutex<()> = Mutex::new(());

fn secret_service_running() -> bool {
    if cfg!(test) {
        return false;
    }
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return false;
    }
    let Ok(conn) = zbus::blocking::Connection::session() else {
        return false;
    };
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &("org.freedesktop.secrets",),
    )
    .ok()
    .and_then(|r| r.body().deserialize::<bool>().ok())
    .unwrap_or(false)
}

fn vault_path() -> PathBuf {
    crate::model::config_dir()
        .join("credentials")
        .join("linux-vault.json")
}

fn read_vault() -> BTreeMap<String, String> {
    let Ok(raw) = fs::read(vault_path()) else {
        return BTreeMap::new();
    };
    serde_json::from_slice(&raw).unwrap_or_default()
}

fn write_vault(map: &BTreeMap<String, String>) -> Result<(), String> {
    let path = vault_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建凭据目录：{e}"))?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let bytes = serde_json::to_vec(map).map_err(|e| format!("序列化凭据失败：{e}"))?;
    crate::model::atomic_write(&path, &bytes).map_err(|e| format!("写入凭据失败：{e}"))?;
    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    Ok(())
}

fn vault_key(service: &str, user: &str) -> String {
    format!("{service}\x1f{user}")
}

pub fn set(service: &str, user: &str, secret: &str) -> Result<(), String> {
    if secret_service_running() {
        if let Ok(entry) = keyring::Entry::new(service, user) {
            if entry.set_password(secret).is_ok() {
                return Ok(());
            }
        }
    }
    let _guard = VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = read_vault();
    map.insert(vault_key(service, user), secret.to_string());
    write_vault(&map)
}

pub fn get(service: &str, user: &str) -> Option<String> {
    if secret_service_running() {
        if let Ok(entry) = keyring::Entry::new(service, user) {
            if let Ok(val) = entry.get_password() {
                return Some(val);
            }
        }
    }
    let _guard = VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    read_vault().get(&vault_key(service, user)).cloned()
}

pub fn delete(service: &str, user: &str) -> Result<(), String> {
    if secret_service_running() {
        if let Ok(entry) = keyring::Entry::new(service, user) {
            let _ = entry.delete_credential();
        }
    }
    let _guard = VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut map = read_vault();
    if map.remove(&vault_key(service, user)).is_some() {
        write_vault(&map)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_vault_round_trip_and_permissions() {
        let key = format!("test-user-{}", std::process::id());
        set("daozai.test", &key, "s3cr3t-value").unwrap();
        assert_eq!(get("daozai.test", &key).as_deref(), Some("s3cr3t-value"));
        let mode = fs::metadata(vault_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        delete("daozai.test", &key).unwrap();
        assert_eq!(get("daozai.test", &key), None);
    }
}
