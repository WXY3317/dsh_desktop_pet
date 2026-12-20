//! Ubuntu 24.04 / Linux 实时性能采样（`/proc`、`/sys`、`statvfs` 与可选 `nvidia-smi` / DRM GPU）。

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{Process, Reading, Volume, LIST_LEN};

#[derive(Default, Clone, Copy)]
struct CpuTimes {
    total: u64,
    idle: u64,
    kernel: u64,
}

#[derive(Default)]
pub(super) struct Sampler {
    prev_cpu: Option<CpuTimes>,
    prev_cores: Vec<CpuTimes>,
    prev_net: Option<(Instant, u64, u64)>,
    prev_disk: Option<(Instant, u64, u64, u64)>,
    prev_procs: HashMap<u32, (u64, u64)>, // pid -> (cpu_ticks, io_bytes)
    prev_proc_at: Option<Instant>,
    last_gpu_at: Option<Instant>,
    cached_gpu: GpuSnap,
    clk_tck: f64,
}

#[derive(Default, Clone)]
struct GpuSnap {
    load: Option<f32>,
    name: String,
    temp: Option<f32>,
    vram: Option<(u64, u64)>,
}

impl Sampler {
    pub fn read(&mut self, at: Instant, detail: bool) -> Reading {
        if self.clk_tck <= 0.0 {
            let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            self.clk_tck = if t > 0 { t as f64 } else { 100.0 };
        }
        let mut r = Reading::default();

        // 1. CPU 总占比、内核态与逐核占比
        let (total_now, cores_now) = read_proc_stat();
        if let (Some(prev), Some(now)) = (self.prev_cpu, total_now) {
            let dt = now.total.saturating_sub(prev.total);
            if dt > 0 {
                let busy = dt.saturating_sub(now.idle.saturating_sub(prev.idle));
                r.cpu = Some((busy as f32 / dt as f32 * 100.0).clamp(0.0, 100.0));
                let dk = now.kernel.saturating_sub(prev.kernel);
                r.cpu_kernel = Some((dk as f32 / dt as f32 * 100.0).clamp(0.0, 100.0));
            }
        }
        if detail && !cores_now.is_empty() && self.prev_cores.len() == cores_now.len() {
            r.cores = self
                .prev_cores
                .iter()
                .zip(&cores_now)
                .map(|(p, n)| {
                    let dt = n.total.saturating_sub(p.total);
                    if dt == 0 {
                        0.0
                    } else {
                        let busy = dt.saturating_sub(n.idle.saturating_sub(p.idle));
                        (busy as f32 / dt as f32 * 100.0).clamp(0.0, 100.0)
                    }
                })
                .collect();
        }
        self.prev_cpu = total_now;
        self.prev_cores = cores_now;
        if detail {
            r.cpu_mhz = read_cpu_mhz();
        }

        // 2. 内存（/proc/meminfo）
        read_meminfo(&mut r);

        // 3. 网络吞吐、链路速率与累计流量
        let (rx_bytes, tx_bytes, link_speed) = read_network_totals();
        r.net_total = Some([rx_bytes, tx_bytes]);
        r.link_speed = link_speed;
        if let Some((prev_at, prx, ptx)) = self.prev_net {
            let dt = at.duration_since(prev_at).as_secs_f64();
            if dt > 0.05 {
                r.network = [
                    Some((rx_bytes.saturating_sub(prx) as f64 / dt) as f32),
                    Some((tx_bytes.saturating_sub(ptx) as f64 / dt) as f32),
                ];
            }
        }
        self.prev_net = Some((at, rx_bytes, tx_bytes));

        // 4. 磁盘吞吐与活动时间占比
        let (rd_bytes, wr_bytes, io_ms) = read_diskstats();
        if let Some((prev_at, prd, pwr, pio)) = self.prev_disk {
            let dt = at.duration_since(prev_at).as_secs_f64();
            if dt > 0.05 {
                r.disk = [
                    Some((rd_bytes.saturating_sub(prd) as f64 / dt) as f32),
                    Some((wr_bytes.saturating_sub(pwr) as f64 / dt) as f32),
                ];
                let dms = io_ms.saturating_sub(pio) as f64;
                r.disk_active = Some(((dms / (dt * 1000.0)) * 100.0).clamp(0.0, 100.0) as f32);
            }
        }
        self.prev_disk = Some((at, rd_bytes, wr_bytes, io_ms));

        // 5. GPU（DRM sysfs / nvidia-smi，每 2 秒最多刷新一次降低开销）
        if self
            .last_gpu_at
            .is_none_or(|last| at.duration_since(last) >= Duration::from_secs(2))
        {
            self.cached_gpu = read_gpu();
            self.last_gpu_at = Some(at);
        }
        r.gpu = self.cached_gpu.load;
        r.gpu_name = self.cached_gpu.name.clone();
        r.gpu_temp = self.cached_gpu.temp;
        r.video_memory = self.cached_gpu.vram;

        // 6. 详情模式：本地挂载分区 + 进程排行
        if detail {
            r.volumes = read_volumes();
            self.sample_processes(at, &mut r);
        }

        r
    }

    fn sample_processes(&mut self, at: Instant, r: &mut Reading) {
        let num_cpus = self.prev_cores.len().max(1) as f64;
        let dt = self
            .prev_proc_at
            .map(|p| at.duration_since(p).as_secs_f64())
            .unwrap_or(0.0);
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;

        let mut next_prev = HashMap::new();
        let mut grouped: HashMap<String, Process> = HashMap::new();

        if let Ok(entries) = fs::read_dir("/proc") {
            for ent in entries.flatten() {
                let Ok(pid) = ent.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                let pdir = ent.path();
                let Ok(stat) = fs::read_to_string(pdir.join("stat")) else {
                    continue;
                };
                let Some(lpar) = stat.find('(') else { continue };
                let Some(rpar) = stat.rfind(')') else { continue };
                if rpar <= lpar + 1 {
                    continue;
                }
                let name = stat[lpar + 1..rpar].to_string();
                let fields: Vec<&str> = stat[rpar + 2..].split_whitespace().collect();
                if fields.len() < 22 {
                    continue;
                }
                let utime: u64 = fields[11].parse().unwrap_or(0);
                let stime: u64 = fields[12].parse().unwrap_or(0);
                let rss_pages: u64 = fields[21].parse().unwrap_or(0);
                let cpu_ticks = utime.saturating_add(stime);
                let mem_bytes = rss_pages.saturating_mul(page_size);

                let io_bytes = read_proc_io(&pdir);
                next_prev.insert(pid, (cpu_ticks, io_bytes));

                let (cpu_pct, io_rate) = if dt > 0.1 {
                    if let Some(&(prev_ticks, prev_io)) = self.prev_procs.get(&pid) {
                        let dcpu = cpu_ticks.saturating_sub(prev_ticks) as f64 / self.clk_tck;
                        let pct = ((dcpu / dt / num_cpus) * 100.0).clamp(0.0, 100.0) as f32;
                        let dio = io_bytes.saturating_sub(prev_io) as f64 / dt;
                        (pct, dio as f32)
                    } else {
                        (0.0, 0.0)
                    }
                } else {
                    (0.0, 0.0)
                };

                let entry = grouped.entry(name.clone()).or_insert_with(|| Process {
                    name,
                    cpu: 0.0,
                    memory: 0,
                    io: 0.0,
                    pid: pid as usize,
                    icon: None,
                });
                entry.cpu += cpu_pct;
                entry.io += io_rate;
                if mem_bytes > entry.memory {
                    entry.pid = pid as usize;
                }
                entry.memory = entry.memory.saturating_add(mem_bytes);
            }
        }

        self.prev_procs = next_prev;
        self.prev_proc_at = Some(at);

        let all: Vec<Process> = grouped.into_values().collect();
        let mut by_mem = all.clone();
        by_mem.sort_by(|a, b| b.memory.cmp(&a.memory));
        by_mem.truncate(LIST_LEN);
        r.by_memory = by_mem;

        if dt > 0.1 {
            let mut by_cpu = all.clone();
            by_cpu.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
            by_cpu.truncate(LIST_LEN);
            r.by_cpu = by_cpu;

            let mut by_io = all;
            by_io.sort_by(|a, b| b.io.total_cmp(&a.io));
            by_io.truncate(LIST_LEN);
            r.by_io = by_io;
        }
    }
}

fn read_proc_io(pdir: &Path) -> u64 {
    let Ok(raw) = fs::read_to_string(pdir.join("io")) else {
        return 0;
    };
    let mut total = 0u64;
    for line in raw.lines() {
        if let Some(rest) = line
            .strip_prefix("read_bytes:")
            .or_else(|| line.strip_prefix("write_bytes:"))
        {
            if let Ok(v) = rest.trim().parse::<u64>() {
                total = total.saturating_add(v);
            }
        }
    }
    total
}

fn read_proc_stat() -> (Option<CpuTimes>, Vec<CpuTimes>) {
    let Ok(raw) = fs::read_to_string("/proc/stat") else {
        return (None, Vec::new());
    };
    let mut total = None;
    let mut cores = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(tag) = parts.next() else { continue };
        if tag == "cpu" || (tag.starts_with("cpu") && tag[3..].bytes().all(|b| b.is_ascii_digit()))
        {
            let nums: Vec<u64> = parts.filter_map(|s| s.parse().ok()).collect();
            if nums.len() >= 4 {
                let sum: u64 = nums.iter().copied().sum();
                let idle = nums[3].saturating_add(*nums.get(4).unwrap_or(&0));
                let kernel = nums[2]
                    .saturating_add(*nums.get(5).unwrap_or(&0))
                    .saturating_add(*nums.get(6).unwrap_or(&0));
                let ct = CpuTimes {
                    total: sum,
                    idle,
                    kernel,
                };
                if tag == "cpu" {
                    total = Some(ct);
                } else {
                    cores.push(ct);
                }
            }
        }
    }
    (total, cores)
}

fn read_cpu_mhz() -> Option<f32> {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") {
        for ent in entries.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with("cpu") && name[3..].bytes().all(|b| b.is_ascii_digit()) {
                let p = ent.path().join("cpufreq/scaling_cur_freq");
                if let Ok(raw) = fs::read_to_string(p) {
                    if let Ok(khz) = raw.trim().parse::<f64>() {
                        sum += khz / 1000.0;
                        count += 1;
                    }
                }
            }
        }
    }
    if count > 0 {
        return Some((sum / count as f64) as f32);
    }
    if let Ok(raw) = fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("cpu MHz") {
                if let Some((_, val)) = rest.split_once(':') {
                    if let Ok(mhz) = val.trim().parse::<f64>() {
                        sum += mhz;
                        count += 1;
                    }
                }
            }
        }
    }
    (count > 0).then(|| (sum / count as f64) as f32)
}

fn read_meminfo(r: &mut Reading) {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return;
    };
    let mut kv: HashMap<&str, u64> = HashMap::new();
    for line in raw.lines() {
        if let Some((k, rest)) = line.split_once(':') {
            if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                kv.insert(k.trim(), kb.saturating_mul(1024));
            }
        }
    }
    let total = kv.get("MemTotal").copied().unwrap_or(0);
    if total == 0 {
        return;
    }
    let avail = kv
        .get("MemAvailable")
        .copied()
        .unwrap_or_else(|| kv.get("MemFree").copied().unwrap_or(0));
    let used = total.saturating_sub(avail);
    let free = kv.get("MemFree").copied().unwrap_or(0);
    let cache = kv
        .get("Buffers")
        .copied()
        .unwrap_or(0)
        .saturating_add(kv.get("Cached").copied().unwrap_or(0))
        .saturating_add(kv.get("SReclaimable").copied().unwrap_or(0));
    let kernel = kv
        .get("SUnreclaim")
        .copied()
        .or_else(|| kv.get("Slab").copied())
        .unwrap_or(0);

    r.memory = Some((used, total));
    r.memory_free = Some(free);
    r.memory_cache = Some(cache);
    r.memory_kernel = Some(kernel);
}

fn read_network_totals() -> (u64, u64, Option<u64>) {
    let Ok(raw) = fs::read_to_string("/proc/net/dev") else {
        return (0, 0, None);
    };
    let mut rx = 0u64;
    let mut tx = 0u64;
    let mut link_bps: Option<u64> = None;
    for line in raw.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface == "lo"
            || iface.starts_with("docker")
            || iface.starts_with("br-")
            || iface.starts_with("veth")
            || iface.starts_with("virbr")
        {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() >= 10 {
            rx = rx.saturating_add(cols[0].parse::<u64>().unwrap_or(0));
            tx = tx.saturating_add(cols[8].parse::<u64>().unwrap_or(0));
        }
        if let Ok(speed_mbps) = fs::read_to_string(format!("/sys/class/net/{iface}/speed")) {
            if let Ok(mbps) = speed_mbps.trim().parse::<i64>() {
                if mbps > 0 {
                    let bps = (mbps as u64).saturating_mul(1_000_000);
                    link_bps = Some(link_bps.map_or(bps, |cur| cur.max(bps)));
                }
            }
        }
    }
    (rx, tx, link_bps)
}

fn read_diskstats() -> (u64, u64, u64) {
    let Ok(raw) = fs::read_to_string("/proc/diskstats") else {
        return (0, 0, 0);
    };
    let mut rd_sectors = 0u64;
    let mut wr_sectors = 0u64;
    let mut io_ms = 0u64;
    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 13 {
            continue;
        }
        let dev = cols[2];
        // 只统计物理块设备（避免分区与整盘重复计算）
        if !Path::new(&format!("/sys/block/{dev}")).is_dir() {
            continue;
        }
        if dev.starts_with("loop") || dev.starts_with("ram") || dev.starts_with("zram") {
            continue;
        }
        rd_sectors = rd_sectors.saturating_add(cols[5].parse::<u64>().unwrap_or(0));
        wr_sectors = wr_sectors.saturating_add(cols[9].parse::<u64>().unwrap_or(0));
        io_ms = io_ms.saturating_add(cols[12].parse::<u64>().unwrap_or(0));
    }
    (
        rd_sectors.saturating_mul(512),
        wr_sectors.saturating_mul(512),
        io_ms,
    )
}

fn read_volumes() -> Vec<Volume> {
    let Ok(raw) = fs::read_to_string("/proc/mounts") else {
        return Vec::new();
    };
    let mut seen_devs = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let dev = cols[0];
        let mount = cols[1].replace("\\040", " ");
        let fstype = cols[2];
        if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") {
            continue;
        }
        if mount.starts_with("/snap") || mount.starts_with("/boot/efi") {
            continue;
        }
        if !matches!(
            fstype,
            "ext4" | "ext3" | "ext2" | "btrfs" | "xfs" | "zfs" | "ntfs" | "ntfs3" | "fuseblk" | "vfat" | "exfat" | "f2fs"
        ) {
            continue;
        }
        if !seen_devs.insert(dev.to_string()) {
            continue;
        }
        let Ok(cpath) = CString::new(mount.as_str()) else {
            continue;
        };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(cpath.as_ptr(), &mut st) } != 0 {
            continue;
        }
        let frsize = st.f_frsize as u64;
        let total = (st.f_blocks as u64).saturating_mul(frsize);
        let free = (st.f_bfree as u64).saturating_mul(frsize);
        if total == 0 {
            continue;
        }
        let used = total.saturating_sub(free);
        let short_label = if mount == "/" {
            "/".to_string()
        } else {
            Path::new(&mount)
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| format!("/{s}"))
                .unwrap_or_else(|| mount.clone())
        };
        out.push(Volume {
            letter: short_label.chars().next().unwrap_or('/'),
            label: short_label,
            used,
            total,
        });
    }
    out.sort_by(|a, b| (a.label != "/").cmp(&(b.label != "/")).then(a.label.cmp(&b.label)));
    out
}

fn read_gpu() -> GpuSnap {
    // 1. 优先尝试 NVIDIA GPU（nvidia-smi）
    if let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,temperature.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = text.lines().next() {
                let parts: Vec<&str> = line.split(',').map(str::trim).collect();
                if parts.len() >= 5 {
                    let name = parts[0].to_string();
                    let load = parts[1].parse::<f32>().ok().map(|v| v.clamp(0.0, 100.0));
                    let temp = parts[2].parse::<f32>().ok();
                    let vram = parts[3]
                        .parse::<u64>()
                        .ok()
                        .zip(parts[4].parse::<u64>().ok())
                        .map(|(u, t)| (u.saturating_mul(1024 * 1024), t.saturating_mul(1024 * 1024)));
                    return GpuSnap {
                        load,
                        name,
                        temp,
                        vram,
                    };
                }
            }
        }
    }

    // 2. AMD / Intel DRM sysfs
    if let Ok(entries) = fs::read_dir("/sys/class/drm") {
        for ent in entries.flatten() {
            let cname = ent.file_name().to_string_lossy().to_string();
            if !cname.starts_with("card") || cname.contains('-') {
                continue;
            }
            let dev = ent.path().join("device");
            let busy = fs::read_to_string(dev.join("gpu_busy_percent"))
                .ok()
                .and_then(|s| s.trim().parse::<f32>().ok());
            let vram_used = fs::read_to_string(dev.join("mem_info_vram_used"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            let vram_total = fs::read_to_string(dev.join("mem_info_vram_total"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            let temp = fs::read_dir(dev.join("hwmon")).ok().and_then(|mut rd| {
                rd.find_map(|h| {
                    let hp = h.ok()?.path().join("temp1_input");
                    fs::read_to_string(hp)
                        .ok()?
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .map(|mc| mc / 1000.0)
                })
            });
            if busy.is_some() || vram_total.is_some() || temp.is_some() {
                let vendor = fs::read_to_string(dev.join("vendor"))
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                let name = match vendor.as_str() {
                    "0x1002" => "AMD Radeon GPU".into(),
                    "0x8086" => "Intel Graphics".into(),
                    "0x10de" => "NVIDIA GPU".into(),
                    _ => format!("GPU ({cname})"),
                };
                return GpuSnap {
                    load: busy.map(|v| v.clamp(0.0, 100.0)),
                    name,
                    temp,
                    vram: vram_used.zip(vram_total),
                };
            }
        }
    }
    GpuSnap::default()
}
