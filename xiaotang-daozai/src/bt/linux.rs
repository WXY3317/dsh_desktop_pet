//! Ubuntu 24.04 / Linux 蓝牙设备（BlueZ D-Bus `org.bluez`）与 2.4G USB 接收器（`/sys/bus/usb`）监控。

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use super::compat::{builtin_receivers, Store};
use super::state::{BatteryReading, BatterySource, Device, DeviceKind};

type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>;

fn read_bluez_devices() -> Vec<Device> {
    let Ok(conn) = Connection::system() else {
        return Vec::new();
    };
    let Ok(reply) = conn.call_method(
        Some("org.bluez"),
        "/",
        Some("org.freedesktop.DBus.ObjectManager"),
        "GetManagedObjects",
        &(),
    ) else {
        return Vec::new();
    };
    let Ok(objects) = reply.body().deserialize::<ManagedObjects>() else {
        return Vec::new();
    };

    let now = Instant::now();
    let mut devices = Vec::new();
    for (path, ifaces) in objects {
        let Some(dev) = ifaces.get("org.bluez.Device1") else {
            continue;
        };
        let connected = dev
            .get("Connected")
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false);
        if !connected {
            continue;
        }
        let name = dev
            .get("Alias")
            .and_then(|v| <&str>::try_from(v).ok())
            .or_else(|| dev.get("Name").and_then(|v| <&str>::try_from(v).ok()))
            .unwrap_or("蓝牙设备")
            .trim()
            .to_string();
        let address = dev
            .get("Address")
            .and_then(|v| <&str>::try_from(v).ok())
            .map(str::to_string)
            .unwrap_or_else(|| path.to_string());
        let class = dev.get("Class").and_then(|v| u32::try_from(v).ok());
        let appearance = dev
            .get("Appearance")
            .and_then(|v| u16::try_from(v).ok())
            .map(u32::from);
        let (classic, code) = if class.is_some() {
            (true, class)
        } else {
            (false, appearance)
        };
        let kind = super::device_kind(&name, classic, code);

        let battery = ifaces
            .get("org.bluez.Battery1")
            .and_then(|b| b.get("Percentage"))
            .and_then(|v| u8::try_from(v).ok())
            .map(|p| p.min(100));
        let reading = battery.map(|pct| BatteryReading::new(pct, BatterySource::Gatt, now, None));

        devices.push(Device {
            id: address,
            name,
            battery,
            kind,
            reading,
            connected: true,
        });
    }

    // 补充 /sys/class/power_supply 中由内核 HID++ 驱动上报的外设电量（如 Logitech/Keychron 等）
    if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
        for ent in entries.flatten() {
            let p = ent.path();
            let scope = fs::read_to_string(p.join("scope"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if scope != "device" {
                continue;
            }
            let cap = fs::read_to_string(p.join("capacity"))
                .ok()
                .and_then(|s| s.trim().parse::<u8>().ok())
                .map(|v| v.min(100));
            let Some(pct) = cap else { continue };
            let name = fs::read_to_string(p.join("model_name"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ent.file_name().to_string_lossy().to_string());
            let status = fs::read_to_string(p.join("status"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let charging = match status.as_str() {
                "charging" => Some(true),
                "discharging" => Some(false),
                _ => None,
            };
            // 若已存在同名 BlueZ 设备则补充其电量，否则作为独立外设加入
            if let Some(existing) = devices.iter_mut().find(|d| d.name.eq_ignore_ascii_case(&name)) {
                if existing.battery.is_none() {
                    existing.battery = Some(pct);
                    existing.reading = Some(BatteryReading::new(
                        pct,
                        BatterySource::Windows,
                        now,
                        charging,
                    ));
                }
            } else {
                let id = format!("hid:{}", ent.file_name().to_string_lossy());
                let kind = super::device_kind(&name, false, None);
                devices.push(Device {
                    id,
                    name,
                    battery: Some(pct),
                    kind,
                    reading: Some(BatteryReading::new(pct, BatterySource::Windows, now, charging)),
                    connected: true,
                });
            }
        }
    }

    devices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    devices
}

pub(super) fn run(tx: SyncSender<Vec<Device>>, stop: Arc<AtomicBool>) {
    let mut last: Option<Vec<Device>> = None;
    while !stop.load(Ordering::Relaxed) {
        let current = read_bluez_devices();
        let changed = last.as_ref().is_none_or(|prev| {
            prev.len() != current.len()
                || prev.iter().zip(&current).any(|(a, b)| {
                    a.id != b.id
                        || a.name != b.name
                        || a.battery != b.battery
                        || a.kind != b.kind
                        || a.connected != b.connected
                })
        });
        if changed {
            last = Some(current.clone());
            let _ = tx.try_send(current);
        }
        for _ in 0..40 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn scan_usb_receivers(store: &Store) -> Vec<Device> {
    let builtin = builtin_receivers();
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for ent in entries.flatten() {
        let fname = ent.file_name().to_string_lossy().to_string();
        // 跳过接口目录（如 "1-2:1.0"）和 root hub（"usb1"）
        if fname.contains(':') || fname.starts_with("usb") {
            continue;
        }
        let p = ent.path();
        let Ok(vid) = fs::read_to_string(p.join("idVendor")) else {
            continue;
        };
        let Ok(pid) = fs::read_to_string(p.join("idProduct")) else {
            continue;
        };
        let vid = vid.trim().to_ascii_uppercase();
        let pid = pid.trim().to_ascii_uppercase();
        if vid.len() != 4 || pid.len() != 4 {
            continue;
        }
        let hw = format!("VID_{vid}&PID_{pid}");
        let name = store
            .package()
            .and_then(|pkg| pkg.receiver_name(&hw).map(str::to_string))
            .or_else(|| builtin.receiver_name(&hw).map(str::to_string));
        let Some(name) = name else { continue };
        let key = format!("usb:{hw}:{fname}");
        if !seen.insert(hw.clone()) {
            continue;
        }
        out.push(Device {
            id: key,
            name,
            battery: None,
            kind: DeviceKind::Receiver24G,
            reading: None,
            connected: true,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub(super) fn run_receivers(
    tx: SyncSender<Vec<Device>>,
    stop: Arc<AtomicBool>,
    store: Store,
    wake: impl Fn() + Send + 'static,
) {
    let mut last: Option<Vec<Device>> = None;
    while !stop.load(Ordering::Relaxed) {
        let current = scan_usb_receivers(&store);
        if last.as_ref() != Some(&current) {
            last = Some(current.clone());
            if tx.try_send(current).is_ok() {
                wake();
            }
        }
        for _ in 0..30 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
