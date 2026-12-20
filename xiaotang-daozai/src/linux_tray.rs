//! Linux 系统托盘（StatusNotifierItem / Ubuntu AppIndicator）、单实例锁、开机自启、桌面通知与提示音。
//!
//! 公共接口与 Windows `tray.rs` 对齐，便于 `main.rs` 与 `app.rs` 无缝复用：
//! - Ubuntu 24.04 GNOME（自带 AppIndicators 扩展）、KDE Plasma、XFCE 均原生显示托盘图标与中文菜单；
//! - 单实例通过 `$XDG_RUNTIME_DIR/daozai.lock` (`flock`) + Unix Socket 唤醒已有实例；
//! - 开机启动写入标准 Freedesktop `$XDG_CONFIG_HOME/autostart/daozai.desktop`；
//! - 桌面通知走 `org.freedesktop.Notifications` D-Bus（失败回退 `notify-send`）；
//! - 提示音走 PipeWire (`pw-play`) / PulseAudio (`paplay`) / ALSA (`aplay`)。

#![cfg(target_os = "linux")]

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use ksni::blocking::{Handle, TrayMethods};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub pet: bool,
    pub minimal: bool,
    pub autostart: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    TogglePet,
    OpenSettings,
    OpenCalendar,
    ToggleMinimal,
    ToggleAutostart,
}

struct DaozaiSni {
    tx: Sender<Event>,
    state: State,
    before_exit: Arc<Mutex<Option<Box<dyn Fn() + Send>>>>,
}

fn sni_icon() -> ksni::Icon {
    static ICON: OnceLock<ksni::Icon> = OnceLock::new();
    ICON.get_or_init(|| {
        let img = image::load_from_memory(include_bytes!("../assets/daozai-logo.png"))
            .expect("岛仔图标资源应有效")
            .thumbnail(32, 32)
            .to_rgba8();
        let (width, height) = (img.width() as i32, img.height() as i32);
        let mut data = img.into_raw();
        for pixel in data.chunks_exact_mut(4) {
            pixel.rotate_right(1); // RGBA -> ARGB (network byte order)
        }
        ksni::Icon {
            width,
            height,
            data,
        }
    })
    .clone()
}

impl ksni::Tray for DaozaiSni {
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "daozai".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn title(&self) -> String {
        "岛仔".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![sni_icon()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "岛仔 · Daozai".into(),
            description: "左键打开设置，右键打开菜单".into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send(Event::OpenSettings);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            CheckmarkItem {
                label: "开机启动".into(),
                checked: self.state.autostart,
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(Event::ToggleAutostart);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "吉祥物".into(),
                checked: self.state.pet,
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(Event::TogglePet);
                }),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "极简刘海".into(),
                checked: self.state.minimal,
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(Event::ToggleMinimal);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "设置…".into(),
                icon_name: "preferences-system".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.tx.send(Event::OpenSettings);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "退出".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self| {
                    if let Ok(mut guard) = this.before_exit.lock() {
                        if let Some(cb) = guard.take() {
                            cb();
                        }
                    }
                    cleanup_runtime_socket();
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub struct Tray {
    rx: Receiver<Event>,
    handle: Option<Handle<DaozaiSni>>,
    last_state: Mutex<State>,
    before_exit: Arc<Mutex<Option<Box<dyn Fn() + Send>>>>,
}

impl Tray {
    pub fn start_with_exit(
        initial: State,
        before_exit: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        let (tx, rx) = channel();
        let before_exit: Arc<Mutex<Option<Box<dyn Fn() + Send>>>> =
            Arc::new(Mutex::new(Some(Box::new(before_exit))));

        // 启动单实例 IPC 监听线程（接收重复启动的 --settings / --calendar 唤醒信号）
        start_ipc_listener(tx.clone());

        let sni = DaozaiSni {
            tx,
            state: initial,
            before_exit: Arc::clone(&before_exit),
        };
        let handle = sni.assume_sni_available(true).spawn().ok();

        Some(Self {
            rx,
            handle,
            last_state: Mutex::new(initial),
            before_exit,
        })
    }

    pub fn sync(&self, state: State) {
        let mut guard = self.last_state.lock().unwrap_or_else(|e| e.into_inner());
        if *guard == state {
            return;
        }
        *guard = state;
        drop(guard);
        if let Some(handle) = &self.handle {
            let _ = handle.update(|tray| {
                tray.state = state;
            });
        }
    }

    pub fn poll(&self) -> Vec<Event> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn notify(&self, title: &str, body: &str, sound: bool) {
        let title = title.to_string();
        let body = body.to_string();
        std::thread::Builder::new()
            .name("daozai-notify".into())
            .spawn(move || {
                if !send_dbus_notification(&title, &body, sound) {
                    let mut cmd = std::process::Command::new("notify-send");
                    cmd.args(["-a", "岛仔", &title, &body]);
                    let _ = crate::child_process::spawn(&mut cmd);
                }
            })
            .ok();
    }

    pub fn exit_process(&self) -> ! {
        if let Ok(mut guard) = self.before_exit.lock() {
            if let Some(cb) = guard.take() {
                cb();
            }
        }
        if let Some(handle) = &self.handle {
            handle.shutdown().wait();
        }
        cleanup_runtime_socket();
        std::process::exit(0);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.shutdown();
        }
        cleanup_runtime_socket();
    }
}

fn send_dbus_notification(title: &str, body: &str, sound: bool) -> bool {
    let Ok(conn) = zbus::blocking::Connection::session() else {
        return false;
    };
    let mut hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
        std::collections::HashMap::new();
    hints.insert("desktop-entry", zbus::zvariant::Value::from("daozai"));
    if !sound {
        hints.insert("suppress-sound", zbus::zvariant::Value::from(true));
    }
    let actions: Vec<&str> = Vec::new();
    let res = conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &("岛仔", 0u32, "daozai", title, body, actions, hints, 5000i32),
    );
    res.is_ok()
}

// ---------------- 健康提示音 ----------------

pub fn play_health_sound() {
    std::thread::Builder::new()
        .name("daozai-sound".into())
        .spawn(|| {
            const WAV: &[u8] = include_bytes!("../assets/health-reminder.wav");
            let path = runtime_dir().join("daozai-health-reminder.wav");
            if !path.is_file() {
                let _ = fs::write(&path, WAV);
            }
            for (bin, args) in [
                ("pw-play", vec![path.to_string_lossy().into_owned()]),
                ("paplay", vec![path.to_string_lossy().into_owned()]),
                ("aplay", vec!["-q".into(), path.to_string_lossy().into_owned()]),
            ] {
                let mut cmd = std::process::Command::new(bin);
                cmd.args(&args);
                if crate::child_process::spawn(&mut cmd).is_ok() {
                    return;
                }
            }
        })
        .ok();
}

// ---------------- 单实例锁与唤醒 ----------------

fn runtime_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(dir.trim());
        if p.is_dir() {
            return p;
        }
    }
    std::env::temp_dir()
}

fn lock_file_path() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    runtime_dir().join(format!("daozai-{uid}.lock"))
}

fn socket_path() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    runtime_dir().join(format!("daozai-{uid}.sock"))
}

fn cleanup_runtime_socket() {
    let _ = fs::remove_file(socket_path());
}

static INSTANCE_LOCK: OnceLock<File> = OnceLock::new();

pub fn single_instance() -> bool {
    if INSTANCE_LOCK.get().is_some() {
        return true;
    }
    let path = lock_file_path();
    let Ok(file) = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&path)
    else {
        return true;
    };
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return false;
    }
    let _ = INSTANCE_LOCK.set(file);
    true
}

pub fn activate_existing(calendar: bool) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else {
        return false;
    };
    let msg = if calendar { "calendar\n" } else { "settings\n" };
    stream.write_all(msg.as_bytes()).is_ok()
}

fn start_ipc_listener(tx: Sender<Event>) {
    let path = socket_path();
    let _ = fs::remove_file(&path);
    let Ok(listener) = UnixListener::bind(&path) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("daozai-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    let ev = if line.trim() == "calendar" {
                        Event::OpenCalendar
                    } else {
                        Event::OpenSettings
                    };
                    let _ = tx.send(ev);
                }
            }
        });
}

// ---------------- 开机自启（XDG Autostart） ----------------

fn autostart_desktop_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("autostart").join("daozai.desktop"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    let trimmed = home.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(trimmed)
            .join(".config")
            .join("autostart")
            .join("daozai.desktop"),
    )
}

pub fn autostart_enabled() -> bool {
    let Some(path) = autostart_desktop_path() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    !raw.lines().any(|l| {
        let t = l.trim();
        t.eq_ignore_ascii_case("Hidden=true")
            || t.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
    })
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    let path = autostart_desktop_path().ok_or_else(|| "找不到用户配置目录（HOME 未设置）".to_string())?;
    if !enable {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("删除开机启动项失败：{e}"))?;
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 autostart 目录失败：{e}"))?;
    }
    let exec_cmd = std::env::var("DAOZAI_LAUNCH_CMD")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| format!("\"{}\"", p.display()))
        })
        .ok_or_else(|| "无法获取当前可执行文件路径".to_string())?;
    let content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=岛仔 Daozai\n\
         Comment=桌面伙伴与信息岛\n\
         Exec={exec_cmd}\n\
         Icon=daozai\n\
         Terminal=false\n\
         Categories=Utility;\n\
         X-GNOME-Autostart-enabled=true\n\
         X-GNOME-Autostart-Delay=3\n"
    );
    fs::write(&path, content).map_err(|e| format!("写入开机启动项失败：{e}"))?;
    Ok(())
}
