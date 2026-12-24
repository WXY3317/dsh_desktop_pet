//! 邮件全文阅读窗口：现代纸张排版、浅色/深色自适应主题、内嵌/远程图片、表格与指标卡片。
use crate::app::{App, Cmd};
use crate::mail;
use crate::mail_format::{self, Block, Kind, MetricCard, ReaderImage, ReaderLink, ReaderTable};
use crate::mail_manage::Folder;
use eframe::egui::{self, Color32, Stroke};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{mpsc, Arc};
use std::time::Duration;

const MAX_READER_IMAGES: usize = 24;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TEXTURE_DIM: u32 = 1600;

#[derive(Clone, Copy)]
struct ReaderPalette {
    dark: bool,
    canvas: Color32,
    paper: Color32,
    header_bg: Color32,
    subcard: Color32,
    zebra: Color32,
    border: Color32,
    divider: Color32,
    text_primary: Color32,
    text_body: Color32,
    text_muted: Color32,
    accent: Color32,
    accent_soft: Color32,
    danger: Color32,
    danger_soft: Color32,
    positive: Color32,
    btn_bg: Color32,
    btn_hover: Color32,
    quote_bg: Color32,
    quote_bar: Color32,
}

impl ReaderPalette {
    fn of(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                canvas: Color32::from_rgb(20, 22, 27),
                paper: Color32::from_rgb(29, 32, 39),
                header_bg: Color32::from_rgb(29, 32, 39),
                subcard: Color32::from_rgb(37, 41, 50),
                zebra: Color32::from_rgb(33, 36, 44),
                border: Color32::from_rgb(48, 53, 64),
                divider: Color32::from_rgb(44, 48, 58),
                text_primary: Color32::from_rgb(241, 244, 249),
                text_body: Color32::from_rgb(212, 217, 226),
                text_muted: Color32::from_rgb(142, 150, 166),
                accent: Color32::from_rgb(96, 165, 250),
                accent_soft: Color32::from_rgb(30, 44, 68),
                danger: Color32::from_rgb(248, 113, 113),
                danger_soft: Color32::from_rgb(66, 30, 34),
                positive: Color32::from_rgb(74, 222, 128),
                btn_bg: Color32::from_rgb(41, 45, 55),
                btn_hover: Color32::from_rgb(53, 59, 72),
                quote_bg: Color32::from_rgb(34, 38, 47),
                quote_bar: Color32::from_rgb(96, 165, 250),
            }
        } else {
            Self {
                dark: false,
                canvas: Color32::from_rgb(242, 244, 248),
                paper: Color32::WHITE,
                header_bg: Color32::WHITE,
                subcard: Color32::from_rgb(247, 248, 251),
                zebra: Color32::from_rgb(250, 251, 253),
                border: Color32::from_rgb(226, 230, 238),
                divider: Color32::from_rgb(234, 237, 243),
                text_primary: Color32::from_rgb(20, 24, 31),
                text_body: Color32::from_rgb(48, 55, 68),
                text_muted: Color32::from_rgb(112, 121, 136),
                accent: Color32::from_rgb(37, 99, 235),
                accent_soft: Color32::from_rgb(239, 245, 255),
                danger: Color32::from_rgb(217, 56, 56),
                danger_soft: Color32::from_rgb(254, 242, 242),
                positive: Color32::from_rgb(22, 163, 74),
                btn_bg: Color32::from_rgb(243, 245, 249),
                btn_hover: Color32::from_rgb(231, 235, 243),
                quote_bg: Color32::from_rgb(246, 248, 252),
                quote_bar: Color32::from_rgb(99, 132, 224),
            }
        }
    }
}

enum DecodedImage {
    Raster {
        width: usize,
        height: usize,
        rgba: Vec<u8>,
        has_alpha: bool,
    },
    Svg(Vec<u8>),
}

struct LoadedImage {
    nonce: u64,
    src: String,
    result: Result<DecodedImage, String>,
}

enum ImageEntry {
    Loading,
    Ready {
        texture: egui::TextureHandle,
        size: [usize; 2],
        has_alpha: bool,
    },
    Svg {
        uri: String,
        bytes: Arc<[u8]>,
    },
    Failed(String),
}

#[derive(Clone)]
enum AttachmentStatus {
    Downloading,
    Saved {
        path: std::path::PathBuf,
        note: String,
    },
    Failed(String),
}

enum AttachmentEvent {
    Single {
        nonce: u64,
        index: usize,
        open_after: bool,
        reveal_after: bool,
        previous_saved: Option<std::path::PathBuf>,
        result: Result<Option<std::path::PathBuf>, String>,
    },
    Batch {
        nonce: u64,
        result: Result<Option<(std::path::PathBuf, usize)>, String>,
    },
}

enum AttachmentAction {
    DownloadAndOpen(usize),
    DownloadAndReveal(usize),
    SaveAs(usize),
    SaveAll,
}

pub(crate) struct ImageCache {
    key: Option<(String, u32, Folder)>,
    blocks_key: Option<(Arc<str>, Arc<str>, u32)>,
    blocks: Arc<Vec<Block>>,
    pub show_images: bool,
    pub dark_override: Option<bool>,
    entries: HashMap<String, ImageEntry>,
    rx: Option<mpsc::Receiver<LoadedImage>>,
    tx: Option<mpsc::Sender<LoadedImage>>,
    cid_requested: bool,
    nonce: u64,
    att_entries: HashMap<usize, AttachmentStatus>,
    att_batch_busy: bool,
    att_batch_status: Option<(bool, String, Option<std::path::PathBuf>)>,
    att_rx: Option<mpsc::Receiver<AttachmentEvent>>,
    att_tx: Option<mpsc::Sender<AttachmentEvent>>,
    att_nonce: u64,
    scroll_to_attachments: bool,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self {
            key: None,
            blocks_key: None,
            blocks: Arc::new(Vec::new()),
            show_images: true,
            dark_override: None,
            entries: HashMap::new(),
            rx: None,
            tx: None,
            cid_requested: false,
            nonce: 0,
            att_entries: HashMap::new(),
            att_batch_busy: false,
            att_batch_status: None,
            att_rx: None,
            att_tx: None,
            att_nonce: 0,
            scroll_to_attachments: false,
        }
    }
}

impl ImageCache {
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.blocks_key = None;
        self.blocks = Arc::new(Vec::new());
        self.entries.clear();
        self.rx = None;
        self.tx = None;
        self.cid_requested = false;
        self.nonce = self.nonce.wrapping_add(1);
        self.reset_attachments();
    }

    fn reset_entries(&mut self) {
        self.entries.clear();
        self.rx = None;
        self.tx = None;
        self.cid_requested = false;
        self.nonce = self.nonce.wrapping_add(1);
    }

    fn reset_attachments(&mut self) {
        self.att_entries.clear();
        self.att_batch_busy = false;
        self.att_batch_status = None;
        self.att_rx = None;
        self.att_tx = None;
        self.att_nonce = self.att_nonce.wrapping_add(1);
        self.scroll_to_attachments = false;
    }

    fn blocks_for(&mut self, item: &mail::Item) -> Arc<Vec<Block>> {
        if let Some((summary, html, uid)) = &self.blocks_key {
            if *uid == item.uid && Arc::ptr_eq(summary, &item.summary) && Arc::ptr_eq(html, &item.html) {
                return self.blocks.clone();
            }
        }
        let parsed = Arc::new(mail_format::item_reader_blocks(item));
        self.blocks_key = Some((item.summary.clone(), item.html.clone(), item.uid));
        self.blocks = parsed.clone();
        parsed
    }

    fn sync_mail(&mut self, account: &str, uid: u32, folder: Folder) {
        let next = (account.to_ascii_lowercase(), uid, folder);
        if self.key.as_ref() != Some(&next) {
            self.key = Some(next);
            self.reset_entries();
            self.reset_attachments();
        }
    }

    fn att_busy(&self) -> bool {
        self.att_batch_busy
            || self
                .att_entries
                .values()
                .any(|s| matches!(s, AttachmentStatus::Downloading))
    }

    fn ensure_att_channel(&mut self) -> mpsc::Sender<AttachmentEvent> {
        if self.att_tx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.att_tx = Some(tx);
            self.att_rx = Some(rx);
        }
        self.att_tx.clone().expect("att_tx initialized")
    }

    fn drain_attachments(
        &mut self,
        ctx: &egui::Context,
    ) -> (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>) {
        let mut to_open = Vec::new();
        let mut to_reveal = Vec::new();
        let Some(rx) = &self.att_rx else {
            return (to_open, to_reveal);
        };
        let mut received = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            received.push(ev);
        }
        let mut changed = false;
        for ev in received {
            match ev {
                AttachmentEvent::Single {
                    nonce,
                    index,
                    open_after,
                    reveal_after,
                    previous_saved,
                    result,
                } => {
                    if nonce != self.att_nonce {
                        continue;
                    }
                    changed = true;
                    match result {
                        Ok(Some(path)) => {
                            let note = if reveal_after {
                                to_reveal.push(path.clone());
                                "为安全起见未直接运行，已在文件夹中定位".to_string()
                            } else if open_after {
                                to_open.push(path.clone());
                                "已下载并打开".to_string()
                            } else {
                                "已保存".to_string()
                            };
                            self.att_entries
                                .insert(index, AttachmentStatus::Saved { path, note });
                        }
                        Ok(None) => {
                            if let Some(prev) = previous_saved.filter(|p| p.exists()) {
                                self.att_entries.insert(
                                    index,
                                    AttachmentStatus::Saved {
                                        path: prev,
                                        note: "已保存".into(),
                                    },
                                );
                            } else {
                                self.att_entries.remove(&index);
                            }
                        }
                        Err(err) => {
                            self.att_entries.insert(index, AttachmentStatus::Failed(err));
                        }
                    }
                }
                AttachmentEvent::Batch { nonce, result } => {
                    if nonce != self.att_nonce {
                        continue;
                    }
                    changed = true;
                    self.att_batch_busy = false;
                    match result {
                        Ok(Some((dir, count))) => {
                            self.att_batch_status = Some((
                                false,
                                format!("已保存全部 {count} 个附件"),
                                Some(dir),
                            ));
                        }
                        Ok(None) => {
                            self.att_batch_status = None;
                        }
                        Err(err) => {
                            self.att_batch_status = Some((true, err, None));
                        }
                    }
                }
            }
        }
        if changed {
            ctx.request_repaint();
        }
        (to_open, to_reveal)
    }

    fn start_single_attachment(
        &mut self,
        ctx: &egui::Context,
        account: Option<mail::Account>,
        physical_folder: Folder,
        uid: u32,
        index: usize,
        attachment: mail::Attachment,
        save_as: bool,
        open_after: bool,
        reveal_after: bool,
    ) {
        let previous_saved = match self.att_entries.get(&index) {
            Some(AttachmentStatus::Saved { path, .. }) if path.exists() => Some(path.clone()),
            _ => None,
        };
        let Some(account) = account else {
            self.att_entries.insert(
                index,
                AttachmentStatus::Failed("未找到对应邮箱账号配置，无法下载附件".into()),
            );
            return;
        };
        self.att_entries.insert(index, AttachmentStatus::Downloading);
        let tx = self.ensure_att_channel();
        let nonce = self.att_nonce;
        let ctx_bg = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("daozai-mail-att".into())
            .spawn(move || {
                let result = download_single_attachment(
                    &account,
                    physical_folder,
                    uid,
                    &attachment,
                    save_as,
                    previous_saved.as_deref(),
                );
                let _ = tx.send(AttachmentEvent::Single {
                    nonce,
                    index,
                    open_after,
                    reveal_after,
                    previous_saved,
                    result,
                });
                ctx_bg.request_repaint();
            });
    }

    fn start_batch_attachments(
        &mut self,
        ctx: &egui::Context,
        account: Option<mail::Account>,
        physical_folder: Folder,
        uid: u32,
        attachments: Vec<mail::Attachment>,
    ) {
        if self.att_batch_busy || attachments.is_empty() {
            return;
        }
        let Some(account) = account else {
            self.att_batch_status = Some((true, "未找到对应邮箱账号配置，无法保存附件".into(), None));
            return;
        };
        self.att_batch_busy = true;
        self.att_batch_status = None;
        let tx = self.ensure_att_channel();
        let nonce = self.att_nonce;
        let ctx_bg = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("daozai-mail-att-batch".into())
            .spawn(move || {
                let result = download_all_attachments(&account, physical_folder, uid, &attachments);
                let _ = tx.send(AttachmentEvent::Batch { nonce, result });
                ctx_bg.request_repaint();
            });
    }

    fn drain(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else { return };
        let mut received = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            received.push(msg);
        }
        let mut changed = false;
        for msg in received {
            if msg.nonce != self.nonce {
                continue;
            }
            changed = true;
            match msg.result {
                Ok(DecodedImage::Raster { width, height, rgba, has_alpha }) => {
                    let color = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    let id = format!("mail-img-{}-{}", self.nonce, self.entries.len());
                    let texture = ctx.load_texture(id, color, egui::TextureOptions::LINEAR);
                    self.entries.insert(msg.src, ImageEntry::Ready { texture, size: [width, height], has_alpha });
                }
                Ok(DecodedImage::Svg(bytes)) => {
                    let uri = format!("bytes://mail-img-{}-{}.svg", self.nonce, self.entries.len());
                    self.entries.insert(msg.src, ImageEntry::Svg { uri, bytes: Arc::from(bytes) });
                }
                Err(reason) => {
                    self.entries.insert(msg.src, ImageEntry::Failed(reason));
                }
            }
        }
        if changed {
            ctx.request_repaint();
        }
    }

    fn ensure_started(
        &mut self,
        ctx: &egui::Context,
        account: Option<mail::Account>,
        physical_folder: Folder,
        uid: u32,
        blocks: &[Block],
    ) {
        if !self.show_images {
            return;
        }
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        let Some(tx) = self.tx.clone() else { return };

        let mut seen = HashSet::new();
        let mut remote_batch = Vec::new();
        let mut cid_batch = Vec::new();

        for block in blocks {
            let Block::Image(img) = block else { continue };
            if !seen.insert(img.src.clone()) {
                continue;
            }
            if seen.len() > MAX_READER_IMAGES {
                break;
            }
            if self.entries.contains_key(&img.src) {
                continue;
            }
            let lower = img.src.to_ascii_lowercase();
            if lower.starts_with("data:image/") {
                let decoded = decode_data_uri(&img.src).and_then(|bytes| decode_image_bytes(&bytes));
                match decoded {
                    Ok(DecodedImage::Raster { width, height, rgba, has_alpha }) => {
                        let color = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                        let id = format!("mail-data-img-{}-{}", self.nonce, self.entries.len());
                        let texture = ctx.load_texture(id, color, egui::TextureOptions::LINEAR);
                        self.entries.insert(img.src.clone(), ImageEntry::Ready { texture, size: [width, height], has_alpha });
                    }
                    Ok(DecodedImage::Svg(bytes)) => {
                        let uri = format!("bytes://mail-data-img-{}-{}.svg", self.nonce, self.entries.len());
                        self.entries.insert(img.src.clone(), ImageEntry::Svg { uri, bytes: Arc::from(bytes) });
                    }
                    Err(err) => {
                        self.entries.insert(img.src.clone(), ImageEntry::Failed(err));
                    }
                }
            } else if lower.starts_with("https://") || lower.starts_with("http://") {
                self.entries.insert(img.src.clone(), ImageEntry::Loading);
                remote_batch.push(img.src.clone());
            } else if lower.starts_with("cid:") {
                self.entries.insert(img.src.clone(), ImageEntry::Loading);
                cid_batch.push(img.src.clone());
            }
        }

        if !remote_batch.is_empty() {
            let nonce = self.nonce;
            let tx_remote = tx.clone();
            let ctx_remote = ctx.clone();
            let _ = std::thread::Builder::new().name("daozai-mail-img".into()).spawn(move || {
                for src in remote_batch {
                    let result = fetch_remote_image(&src).and_then(|bytes| decode_image_bytes(&bytes));
                    if tx_remote.send(LoadedImage { nonce, src, result }).is_err() {
                        break;
                    }
                    ctx_remote.request_repaint();
                }
            });
        }

        if !cid_batch.is_empty() && !self.cid_requested {
            self.cid_requested = true;
            #[cfg(windows)]
            if let Some(account) = account {
                let nonce = self.nonce;
                let tx_cid = tx;
                let ctx_cid = ctx.clone();
                let _ = std::thread::Builder::new().name("daozai-mail-cid".into()).spawn(move || {
                    let wanted: Vec<String> = cid_batch.iter().map(|s| mail::fetch::normalize_cid(s)).collect();
                    match mail::fetch::fetch_cid_images(&account, physical_folder, uid, &wanted) {
                        Ok(map) => {
                            for src in cid_batch {
                                let key = mail::fetch::normalize_cid(&src);
                                let result = match map.get(&key) {
                                    Some(bytes) => decode_image_bytes(bytes),
                                    None => Err("未在邮件中找到内嵌图片".into()),
                                };
                                if tx_cid.send(LoadedImage { nonce, src, result }).is_err() {
                                    break;
                                }
                                ctx_cid.request_repaint();
                            }
                        }
                        Err(err) => {
                            for src in cid_batch {
                                if tx_cid.send(LoadedImage { nonce, src, result: Err(err.clone()) }).is_err() {
                                    break;
                                }
                            }
                            ctx_cid.request_repaint();
                        }
                    }
                });
            } else {
                for src in cid_batch {
                    self.entries.insert(src, ImageEntry::Failed("账号未配置，无法读取内嵌图片".into()));
                }
            }
            #[cfg(not(windows))]
            {
                let _ = (account, physical_folder, uid, tx);
                for src in cid_batch {
                    self.entries.insert(src, ImageEntry::Failed("当前平台不支持读取内嵌图片".into()));
                }
            }
        }
    }

    fn loading_count(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, ImageEntry::Loading)).count()
    }

    fn failed_count(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, ImageEntry::Failed(_))).count()
    }
}

fn default_attachments_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        crate::system::downloads_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("岛仔邮件附件")
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir().join("daozai-mail-attachments")
    }
}

fn unique_dest_path(dir: &std::path::Path, raw_filename: &str) -> std::path::PathBuf {
    let clean = mail::sanitize_filename(raw_filename);
    let candidate = dir.join(&clean);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (clean.as_str(), None),
    };
    for n in 1..=999usize {
        let name = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    candidate
}

fn write_attachment_bytes(dest: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("无法创建保存目录：{e}"))?;
    }
    std::fs::write(dest, bytes).map_err(|e| format!("保存附件文件失败：{e}"))
}

#[cfg(windows)]
fn download_single_attachment(
    account: &mail::Account,
    physical_folder: Folder,
    uid: u32,
    attachment: &mail::Attachment,
    save_as: bool,
    existing_path: Option<&std::path::Path>,
) -> Result<Option<std::path::PathBuf>, String> {
    let clean_name = mail::sanitize_filename(&attachment.filename);
    let dest = if save_as {
        let chosen = crate::system::save_file_as("保存邮件附件", &clean_name)
            .map_err(|_| "无法打开保存文件对话框".to_string())?;
        let Some(path) = chosen else {
            return Ok(None);
        };
        path
    } else {
        let dir = default_attachments_dir();
        unique_dest_path(&dir, &clean_name)
    };

    if save_as {
        if let Some(prev) = existing_path.filter(|p| p.exists()) {
            if prev == dest {
                return Ok(Some(dest));
            }
            if let Ok(bytes) = std::fs::read(prev) {
                write_attachment_bytes(&dest, &bytes)?;
                return Ok(Some(dest));
            }
        }
    }

    let bytes = mail::fetch::fetch_attachment(account, physical_folder, uid, attachment)?;
    write_attachment_bytes(&dest, &bytes)?;
    Ok(Some(dest))
}

#[cfg(not(windows))]
fn download_single_attachment(
    _account: &mail::Account,
    _physical_folder: Folder,
    _uid: u32,
    _attachment: &mail::Attachment,
    _save_as: bool,
    _existing_path: Option<&std::path::Path>,
) -> Result<Option<std::path::PathBuf>, String> {
    Err("当前平台暂不支持下载邮件附件".into())
}

#[cfg(windows)]
fn download_all_attachments(
    account: &mail::Account,
    physical_folder: Folder,
    uid: u32,
    attachments: &[mail::Attachment],
) -> Result<Option<(std::path::PathBuf, usize)>, String> {
    let chosen = crate::system::pick_folder_for("选择保存所有附件的文件夹")
        .map_err(|_| "无法打开文件夹选择对话框".to_string())?;
    let Some(dir) = chosen else {
        return Ok(None);
    };
    let downloaded = mail::fetch::fetch_attachments_batch(account, physical_folder, uid, attachments)?;
    let mut saved = 0usize;
    for (filename, bytes) in downloaded {
        let dest = unique_dest_path(&dir, &filename);
        write_attachment_bytes(&dest, &bytes)?;
        saved += 1;
    }
    Ok(Some((dir, saved)))
}

#[cfg(not(windows))]
fn download_all_attachments(
    _account: &mail::Account,
    _physical_folder: Folder,
    _uid: u32,
    _attachments: &[mail::Attachment],
) -> Result<Option<(std::path::PathBuf, usize)>, String> {
    Err("当前平台暂不支持批量保存邮件附件".into())
}

fn fetch_remote_image(url: &str) -> Result<Vec<u8>, String> {
    let mut builder = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(12))
        .redirects(5);
    #[cfg(windows)]
    if let Some(proxy_url) = crate::quota::system_proxy() {
        if let Ok(proxy) = ureq::Proxy::new(&proxy_url) {
            builder = builder.proxy(proxy);
        }
    }
    let agent = builder.build();
    let call = |client: &ureq::Agent| {
        client
            .get(url)
            .set("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) DaozaiMail/1.0")
            .set("Accept", "image/avif,image/webp,image/png,image/jpeg,image/gif,image/svg+xml,*/*;q=0.8")
            .call()
    };
    let response = match call(&agent) {
        Ok(resp) => resp,
        Err(_) => {
            let direct = ureq::AgentBuilder::new().timeout(Duration::from_secs(12)).redirects(5).build();
            call(&direct).map_err(|_| "图片下载失败".to_string())?
        }
    };
    let mut reader = response.into_reader().take((MAX_IMAGE_BYTES + 1) as u64);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(|_| "读取图片内容失败".to_string())?;
    if bytes.is_empty() {
        return Err("图片内容为空".into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("图片体积过大（超过 8MB）".into());
    }
    Ok(bytes)
}

fn decode_data_uri(uri: &str) -> Result<Vec<u8>, String> {
    let rest = uri.get(5..).ok_or_else(|| "无效的图片数据".to_string())?;
    let (meta, data) = rest.split_once(',').ok_or_else(|| "无效的图片数据".to_string())?;
    if meta.to_ascii_lowercase().contains(";base64") {
        use base64::Engine;
        let cleaned: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(cleaned.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.as_bytes()))
            .map_err(|_| "Base64 图片解码失败".to_string())
    } else if meta.to_ascii_lowercase().contains("svg") {
        Ok(percent_decode(data))
    } else {
        Err("暂不支持该内嵌图片编码".into())
    }
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn decode_image_bytes(bytes: &[u8]) -> Result<DecodedImage, String> {
    let trimmed = bytes.iter().position(|&b| !b.is_ascii_whitespace()).map(|i| &bytes[i..]).unwrap_or(bytes);
    if trimmed.starts_with(b"<svg")
        || (trimmed.starts_with(b"<?xml") && std::str::from_utf8(trimmed).is_ok_and(|s| s.contains("<svg")))
    {
        return Ok(DecodedImage::Svg(bytes.to_vec()));
    }
    if let Ok(img) = image::load_from_memory(bytes) {
        let img = if img.width() > MAX_TEXTURE_DIM || img.height() > MAX_TEXTURE_DIM {
            img.resize(MAX_TEXTURE_DIM, MAX_TEXTURE_DIM, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        let (width, height) = (rgba.width() as usize, rgba.height() as usize);
        let has_alpha = rgba.pixels().any(|p| p[3] < 250);
        return Ok(DecodedImage::Raster { width, height, rgba: rgba.into_raw(), has_alpha });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return decode_gif_first_frame(bytes);
    }
    Err("不支持的图片格式".into())
}

/// 轻量纯 Rust GIF87a/89a 首帧解码器（用于银行账单、营销邮件常见的 `.gif` 装饰图与图标）。
fn decode_gif_first_frame(data: &[u8]) -> Result<DecodedImage, String> {
    if data.len() < 13 || (!data.starts_with(b"GIF87a") && !data.starts_with(b"GIF89a")) {
        return Err("无效的 GIF 文件".into());
    }
    let canvas_w = u16::from_le_bytes([data[6], data[7]]) as usize;
    let canvas_h = u16::from_le_bytes([data[8], data[9]]) as usize;
    if canvas_w == 0 || canvas_h == 0 || canvas_w > 4096 || canvas_h > 4096 {
        return Err("GIF 尺寸异常".into());
    }
    let packed = data[10];
    let mut pos = 13usize;
    let gct = if packed & 0x80 != 0 {
        let size = 3usize * (1usize << ((packed & 0x07) + 1));
        if pos + size > data.len() {
            return Err("GIF 全局调色板截断".into());
        }
        let table = &data[pos..pos + size];
        pos += size;
        Some(table)
    } else {
        None
    };

    let mut transparent_idx: Option<u8> = None;
    while pos < data.len() {
        match data[pos] {
            0x21 => {
                pos += 1;
                if pos >= data.len() {
                    break;
                }
                let label = data[pos];
                pos += 1;
                if label == 0xF9 && pos + 5 <= data.len() && data[pos] >= 4 {
                    let gce_flags = data[pos + 1];
                    transparent_idx = if gce_flags & 0x01 != 0 { Some(data[pos + 4]) } else { None };
                }
                while pos < data.len() {
                    let block_len = data[pos] as usize;
                    pos += 1;
                    if block_len == 0 {
                        break;
                    }
                    pos = pos.saturating_add(block_len);
                }
            }
            0x2C => {
                if pos + 10 > data.len() {
                    return Err("GIF 图像块截断".into());
                }
                let left = u16::from_le_bytes([data[pos + 1], data[pos + 2]]) as usize;
                let top = u16::from_le_bytes([data[pos + 3], data[pos + 4]]) as usize;
                let w = u16::from_le_bytes([data[pos + 5], data[pos + 6]]) as usize;
                let h = u16::from_le_bytes([data[pos + 7], data[pos + 8]]) as usize;
                let flags = data[pos + 9];
                pos += 10;
                if w == 0 || h == 0 || left.saturating_add(w) > canvas_w || top.saturating_add(h) > canvas_h {
                    return Err("GIF 帧区域越界".into());
                }
                let lct = if flags & 0x80 != 0 {
                    let size = 3usize * (1usize << ((flags & 0x07) + 1));
                    if pos + size > data.len() {
                        return Err("GIF 局部调色板截断".into());
                    }
                    let table = &data[pos..pos + size];
                    pos += size;
                    Some(table)
                } else {
                    None
                };
                let palette = lct.or(gct).ok_or_else(|| "GIF 缺少调色板".to_string())?;
                if pos >= data.len() {
                    return Err("GIF 缺少图像数据".into());
                }
                let min_code_size = data[pos];
                pos += 1;
                if !(2..=8).contains(&min_code_size) {
                    return Err("GIF LZW 编码参数异常".into());
                }
                let mut compressed = Vec::new();
                while pos < data.len() {
                    let block_len = data[pos] as usize;
                    pos += 1;
                    if block_len == 0 {
                        break;
                    }
                    if pos + block_len > data.len() || compressed.len() + block_len > MAX_IMAGE_BYTES {
                        return Err("GIF 数据块损坏".into());
                    }
                    compressed.extend_from_slice(&data[pos..pos + block_len]);
                    pos += block_len;
                }
                let indices = lzw_decode(&compressed, min_code_size, w * h)?;
                let interlaced = flags & 0x40 != 0;
                let mut rgba = vec![0u8; canvas_w * canvas_h * 4];
                let mut has_alpha = left > 0 || top > 0 || w < canvas_w || h < canvas_h;
                let mut row_map = Vec::with_capacity(h);
                if interlaced {
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        let mut y = start;
                        while y < h {
                            row_map.push(y);
                            y += step;
                        }
                    }
                } else {
                    row_map.extend(0..h);
                }
                for (src_row, &dst_row) in row_map.iter().enumerate() {
                    for x in 0..w {
                        let Some(&idx) = indices.get(src_row * w + x) else { break };
                        let dst = ((top + dst_row) * canvas_w + (left + x)) * 4;
                        if transparent_idx == Some(idx) {
                            has_alpha = true;
                            continue;
                        }
                        let pal = (idx as usize) * 3;
                        if pal + 2 < palette.len() {
                            rgba[dst] = palette[pal];
                            rgba[dst + 1] = palette[pal + 1];
                            rgba[dst + 2] = palette[pal + 2];
                            rgba[dst + 3] = 255;
                        }
                    }
                }
                return Ok(DecodedImage::Raster { width: canvas_w, height: canvas_h, rgba, has_alpha });
            }
            0x3B => break,
            _ => pos += 1,
        }
    }
    Err("GIF 未包含有效图像帧".into())
}

fn lzw_decode(data: &[u8], min_code_size: u8, expected: usize) -> Result<Vec<u8>, String> {
    let clear_code = 1u16 << min_code_size;
    let eoi_code = clear_code + 1;
    let mut code_size = min_code_size + 1;
    let mut next_code = eoi_code + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first_byte = [0u8; 4096];
    for i in 0..clear_code as usize {
        suffix[i] = i as u8;
        first_byte[i] = i as u8;
    }

    let mut out = Vec::with_capacity(expected.min(1024 * 1024));
    let mut stack = Vec::with_capacity(64);
    let mut bit_pos = 0usize;
    let total_bits = data.len() * 8;
    let mut prev_code: Option<u16> = None;

    while bit_pos + code_size as usize <= total_bits && out.len() < expected {
        let mut code = 0u16;
        for b in 0..code_size as usize {
            let idx = bit_pos + b;
            let bit = (data[idx >> 3] >> (idx & 7)) & 1;
            code |= (bit as u16) << b;
        }
        bit_pos += code_size as usize;

        if code == clear_code {
            code_size = min_code_size + 1;
            next_code = eoi_code + 1;
            prev_code = None;
            continue;
        }
        if code == eoi_code {
            break;
        }

        let entry_code = if code < next_code {
            code
        } else if code == next_code {
            let Some(prev) = prev_code else { return Err("GIF LZW 流损坏".into()); };
            stack.push(first_byte[prev as usize]);
            prev
        } else {
            return Err("GIF LZW 码表越界".into());
        };

        let mut cur = entry_code;
        let mut guard = 0usize;
        while cur >= clear_code {
            if guard > 4096 {
                return Err("GIF LZW 循环引用".into());
            }
            guard += 1;
            stack.push(suffix[cur as usize]);
            cur = prefix[cur as usize];
        }
        let first = cur as u8;
        stack.push(first);
        while let Some(b) = stack.pop() {
            out.push(b);
            if out.len() >= expected {
                break;
            }
        }

        if let Some(prev) = prev_code {
            if next_code < 4096 {
                prefix[next_code as usize] = prev;
                suffix[next_code as usize] = first;
                first_byte[next_code as usize] = first_byte[prev as usize];
                next_code += 1;
                if next_code == (1u16 << code_size) && code_size < 12 {
                    code_size += 1;
                }
            }
        }
        prev_code = Some(code);
    }
    Ok(out)
}

/// `**...**` 内的片段用粗体（HTML 的 strong/b），其余常规字重。
fn rich_label(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, strong: bool, formatted: bool) {
    if !formatted || !text.contains("**") {
        let mut label = egui::RichText::new(text.to_owned()).size(size).color(color);
        if strong {
            label = label.strong();
        }
        ui.add(egui::Label::new(label).selectable(true).wrap());
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    for (index, part) in text.split("**").enumerate() {
        if part.is_empty() {
            continue;
        }
        let bold = strong || index % 2 == 1;
        job.append(
            part,
            0.0,
            egui::text::TextFormat {
                font_id: crate::theme::font(size, if bold { crate::theme::W::Bold } else { crate::theme::W::Regular }),
                color,
                ..Default::default()
            },
        );
    }
    ui.add(egui::Label::new(job).selectable(true).wrap());
}

/// 岛内紧凑正文预览（供 `pages.rs::mail_detail` 共用）。
pub(crate) fn body_ui(ui: &mut egui::Ui, lines: &[mail_format::Line], base: f32) {
    let scale = base / 14.0;
    ui.spacing_mut().item_spacing.y = 2.0 * scale;
    ui.spacing_mut().indent = 16.0 * scale;
    for (index, line) in lines.iter().enumerate() {
        match line.kind {
            Kind::Title => {
                ui.add_space(6.0 * scale);
                rich_label(ui, &line.text, base + 4.0 * scale, Color32::WHITE, true, line.rich);
            }
            Kind::Heading => {
                ui.add_space(8.0 * scale);
                rich_label(ui, &line.text, base + 2.0 * scale, Color32::from_gray(248), true, line.rich);
            }
            Kind::Body => rich_label(ui, &line.text, base, Color32::from_gray(232), false, line.rich),
            Kind::Bullet => {
                ui.indent(("mail-bullet", index), |ui| {
                    rich_label(ui, &format!("•  {}", line.text), base, Color32::from_gray(232), false, line.rich);
                });
            }
            Kind::Numbered => {
                ui.indent(("mail-numbered", index), |ui| {
                    rich_label(ui, &line.text, base, Color32::from_gray(232), false, line.rich);
                });
            }
            Kind::Quote => {
                ui.add_space(3.0 * scale);
                ui.indent(("mail-quote", index), |ui| {
                    rich_label(ui, &format!("│  {}", line.text), base - 0.5 * scale, Color32::from_gray(176), false, line.rich);
                });
            }
            Kind::Gap => ui.add_space(7.0 * scale),
            Kind::Divider => {
                ui.add_space(5.0 * scale);
                ui.separator();
                ui.add_space(5.0 * scale);
            }
        }
    }
}

fn sender_avatar(ui: &mut egui::Ui, sender: &str) {
    const PALETTE: [Color32; 6] = [
        Color32::from_rgb(59, 130, 246),
        Color32::from_rgb(99, 102, 241),
        Color32::from_rgb(16, 185, 129),
        Color32::from_rgb(245, 158, 11),
        Color32::from_rgb(236, 72, 153),
        Color32::from_rgb(14, 165, 233),
    ];
    let hash = sender.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    let bg = PALETTE[hash % PALETTE.len()];
    let initial = sender
        .trim()
        .chars()
        .find(|c| c.is_alphanumeric() || !c.is_ascii_punctuation())
        .unwrap_or('邮')
        .to_uppercase()
        .to_string();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 19.0, bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initial,
        crate::theme::font(16.0, crate::theme::W::Bold),
        Color32::WHITE,
    );
}

fn pill_button(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    fg: Color32,
    bg: Color32,
    hover_bg: Color32,
) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        widgets.inactive.weak_bg_fill = bg;
        widgets.inactive.bg_fill = bg;
        widgets.inactive.bg_stroke = Stroke::NONE;
        widgets.hovered.weak_bg_fill = hover_bg;
        widgets.hovered.bg_fill = hover_bg;
        widgets.hovered.bg_stroke = Stroke::NONE;
        widgets.active.weak_bg_fill = hover_bg;
        widgets.active.bg_fill = hover_bg;
        widgets.active.bg_stroke = Stroke::NONE;
        ui.add_enabled(
            enabled,
            egui::Button::new(egui::RichText::new(label).size(12.0).color(fg))
                .corner_radius(7.0)
                .min_size(egui::vec2(0.0, 27.0)),
        )
    })
    .inner
}

fn render_reader_line(ui: &mut egui::Ui, index: usize, line: &mail_format::Line, p: &ReaderPalette) {
    match line.kind {
        Kind::Title => {
            ui.add_space(10.0);
            rich_label(ui, &line.text, 19.0, p.text_primary, true, line.rich);
            ui.add_space(4.0);
        }
        Kind::Heading => {
            ui.add_space(12.0);
            ui.horizontal_top(|ui| {
                let (bar, _) = ui.allocate_exact_size(egui::vec2(3.0, 18.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, 1.5, p.accent);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    rich_label(ui, &line.text, 15.5, p.text_primary, true, line.rich);
                });
            });
            ui.add_space(2.0);
        }
        Kind::Body => {
            rich_label(ui, &line.text, 14.0, p.text_body, false, line.rich);
        }
        Kind::Bullet => {
            ui.indent(("mail-r-bullet", index), |ui| {
                ui.horizontal_top(|ui| {
                    ui.label(egui::RichText::new("•").size(14.0).strong().color(p.accent));
                    ui.vertical(|ui| {
                        rich_label(ui, &line.text, 14.0, p.text_body, false, line.rich);
                    });
                });
            });
        }
        Kind::Numbered => {
            ui.indent(("mail-r-num", index), |ui| {
                rich_label(ui, &line.text, 14.0, p.text_body, false, line.rich);
            });
        }
        Kind::Quote => {
            ui.add_space(4.0);
            let frame = egui::Frame::new()
                .fill(p.quote_bg)
                .corner_radius(7.0)
                .inner_margin(egui::Margin { left: 14, right: 12, top: 8, bottom: 8 });
            let resp = frame.show(ui, |ui| {
                ui.set_min_width((ui.available_width() - 4.0).max(80.0));
                rich_label(ui, &line.text, 13.5, p.text_muted, false, line.rich);
            });
            let bar = egui::Rect::from_min_max(
                resp.response.rect.left_top() + egui::vec2(0.0, 2.0),
                egui::pos2(resp.response.rect.left() + 3.5, resp.response.rect.bottom() - 2.0),
            );
            ui.painter().rect_filled(bar, 1.5, p.quote_bar);
            ui.add_space(4.0);
        }
        Kind::Gap => ui.add_space(8.0),
        Kind::Divider => {
            ui.add_space(8.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, p.divider);
            ui.add_space(8.0);
        }
    }
}

fn delta_color(delta: &str, p: &ReaderPalette) -> Color32 {
    let trimmed = delta.trim();
    let numeric_zero = trimmed
        .trim_start_matches(['+', '-', '↑', '↓', '▲', '▼', ' '])
        .trim_end_matches(['%', '元', '次', '人', ' '])
        .parse::<f64>()
        .is_ok_and(|v| v.abs() < 1e-9);
    if numeric_zero {
        p.text_muted
    } else if trimmed.starts_with('+') || trimmed.starts_with('↑') || trimmed.starts_with('▲') {
        p.positive
    } else if trimmed.starts_with('-') || trimmed.starts_with('↓') || trimmed.starts_with('▼') {
        p.danger
    } else {
        p.text_muted
    }
}

fn render_metric_cards(ui: &mut egui::Ui, cards: &[MetricCard], p: &ReaderPalette) {
    ui.add_space(6.0);
    let avail = ui.available_width().max(200.0);
    let cols = if cards.len() == 2 || avail < 460.0 { 2 } else { 3 };
    let gap = 10.0;
    let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).max(110.0);

    for row in cards.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for card in row {
                egui::Frame::new()
                    .fill(p.subcard)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((card_w - 28.0).max(70.0));
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.add(
                                egui::Label::new(egui::RichText::new(&card.label).size(12.0).color(p.text_muted))
                                    .selectable(true)
                                    .wrap(),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&card.value)
                                        .size(21.0)
                                        .strong()
                                        .color(p.text_primary),
                                )
                                .selectable(true)
                                .wrap(),
                            );
                            if let Some(delta) = &card.delta {
                                let color = delta_color(delta, p);
                                ui.label(egui::RichText::new(delta).size(12.0).strong().color(color));
                            }
                        });
                    });
            }
        });
        ui.add_space(gap);
    }
}

fn render_reader_table(ui: &mut egui::Ui, index: usize, table: &ReaderTable, p: &ReaderPalette) {
    ui.add_space(6.0);
    let avail = ui.available_width().max(200.0);
    let cols = table.rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);

    if table.cards {
        let gap = 10.0;
        let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).max(100.0);
        for row in &table.rows {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for cell in row {
                    if cell.lines.is_empty() {
                        continue;
                    }
                    egui::Frame::new()
                        .fill(p.subcard)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((card_w - 24.0).max(60.0));
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for (i, line) in cell.lines.iter().enumerate() {
                                    let (size, color, bold) = if i == 0 {
                                        (12.0, p.text_muted, false)
                                    } else if i == 1 {
                                        (17.0, p.text_primary, true)
                                    } else {
                                        (12.0, delta_color(line, p), false)
                                    };
                                    rich_label(ui, line, size, color, bold, false);
                                }
                            });
                        });
                }
            });
            ui.add_space(8.0);
        }
        return;
    }

    egui::Frame::new()
        .fill(p.paper)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            let col_w = ((avail - 2.0) / cols as f32).max(64.0);
            for (r_idx, row) in table.rows.iter().enumerate() {
                let is_header = r_idx == 0 && (row.iter().any(|c| c.header) || table.rows.len() > 1);
                let row_bg = if is_header {
                    p.subcard
                } else if r_idx % 2 == 0 {
                    p.zebra
                } else {
                    p.paper
                };
                egui::Frame::new()
                    .fill(row_bg)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_min_width((avail - 22.0).max(120.0));
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            for c_idx in 0..cols {
                                ui.push_id(("tbl-cell", index, r_idx, c_idx), |ui| {
                                    let cell_w = (col_w - 18.0).max(44.0);
                                    ui.set_width(cell_w);
                                    ui.vertical(|ui| {
                                        if let Some(cell) = row.get(c_idx) {
                                            for line in &cell.lines {
                                                let color = if is_header || cell.header { p.text_primary } else { p.text_body };
                                                let size = if is_header || cell.header { 12.5 } else { 13.0 };
                                                rich_label(ui, line, size, color, is_header || cell.header, false);
                                            }
                                        }
                                    });
                                });
                            }
                        });
                    });
                if r_idx + 1 < table.rows.len() {
                    let (div, _) = ui.allocate_exact_size(egui::vec2((avail - 2.0).max(80.0), 1.0), egui::Sense::hover());
                    ui.painter().rect_filled(div, 0.0, p.divider);
                }
            }
        });
    ui.add_space(6.0);
}

fn render_reader_link(ui: &mut egui::Ui, link: &ReaderLink, p: &ReaderPalette, open_link: &mut Option<String>) {
    ui.add_space(3.0);
    let text = if link.label.ends_with('>') || link.label.ends_with('↗') {
        link.label.clone()
    } else {
        format!("{} ↗", link.label)
    };
    let resp = pill_button(ui, &text, true, p.accent, p.accent_soft, p.btn_hover)
        .on_hover_text(&link.url)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *open_link = Some(link.url.clone());
    }
    ui.add_space(3.0);
}

fn render_reader_image(
    ui: &mut egui::Ui,
    img: &ReaderImage,
    cache: &ImageCache,
    p: &ReaderPalette,
    open_link: &mut Option<String>,
) {
    if !cache.show_images {
        if !img.alt.is_empty() {
            ui.label(egui::RichText::new(format!("[图片：{}]", img.alt)).size(12.5).color(p.text_muted));
        }
        return;
    }
    ui.add_space(6.0);
    match cache.entries.get(&img.src) {
        Some(ImageEntry::Ready { texture, size, has_alpha }) => {
            let needs_light_backdrop = *has_alpha && p.dark;
            let max_w = (ui.available_width() - if needs_light_backdrop { 12.0 } else { 4.0 }).max(80.0);
            let mut w = size[0].max(1) as f32;
            let mut h = size[1].max(1) as f32;
            if let Some(hint_w) = img.width.filter(|&hw| hw > 0 && (hw as f32) < w) {
                let ratio = hint_w as f32 / w;
                w = hint_w as f32;
                h *= ratio;
            }
            if w > max_w {
                let ratio = max_w / w;
                w = max_w;
                h *= ratio;
            }
            let draw = |ui: &mut egui::Ui| {
                let resp = ui.add(egui::Image::new((texture.id(), egui::vec2(w, h))).corner_radius(6.0));
                let tip = if img.alt.is_empty() {
                    format!("{} × {}", size[0], size[1])
                } else {
                    format!("{} ({} × {})", img.alt, size[0], size[1])
                };
                resp.on_hover_text(tip);
            };
            if needs_light_backdrop {
                egui::Frame::new()
                    .fill(Color32::from_gray(242))
                    .corner_radius(7.0)
                    .inner_margin(4.0)
                    .show(ui, draw);
            } else {
                draw(ui);
            }
        }
        Some(ImageEntry::Svg { uri, bytes }) => {
            let max_w = (ui.available_width() - 12.0).max(80.0);
            let target_w = img.width.map(|w| (w as f32).min(max_w)).unwrap_or(max_w.min(360.0));
            let draw = |ui: &mut egui::Ui| {
                ui.add(egui::Image::from_bytes(uri.clone(), bytes.clone()).max_width(target_w));
            };
            if p.dark {
                egui::Frame::new()
                    .fill(Color32::from_gray(242))
                    .corner_radius(7.0)
                    .inner_margin(4.0)
                    .show(ui, draw);
            } else {
                draw(ui);
            }
        }
        Some(ImageEntry::Loading) | None => {
            let label = if img.alt.is_empty() {
                "正在加载图片…".to_string()
            } else {
                format!("正在加载图片：{}…", img.alt)
            };
            egui::Frame::new()
                .fill(p.subcard)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(egui::RichText::new(label).size(12.0).color(p.text_muted));
                    });
                });
        }
        Some(ImageEntry::Failed(reason)) => {
            let title = if img.alt.is_empty() {
                format!("[图片加载失败：{reason}]")
            } else {
                format!("[图片：{}（{reason}）]", img.alt)
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(title).size(12.0).color(p.text_muted));
                if (img.src.starts_with("http://") || img.src.starts_with("https://"))
                    && pill_button(ui, "浏览器打开", true, p.accent, p.accent_soft, p.btn_hover).clicked()
                {
                    *open_link = Some(img.src.clone());
                }
            });
        }
    }
    ui.add_space(6.0);
}

fn attachment_badge_style(filename: &str, mime: &str, dark: bool) -> (String, Color32, Color32, &'static str) {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let m = mime.to_ascii_lowercase();
    let pair = |light_fg: (u8, u8, u8), light_bg: (u8, u8, u8), dark_fg: (u8, u8, u8), dark_bg: (u8, u8, u8)| {
        if dark {
            (
                Color32::from_rgb(dark_fg.0, dark_fg.1, dark_fg.2),
                Color32::from_rgb(dark_bg.0, dark_bg.1, dark_bg.2),
            )
        } else {
            (
                Color32::from_rgb(light_fg.0, light_fg.1, light_fg.2),
                Color32::from_rgb(light_bg.0, light_bg.1, light_bg.2),
            )
        }
    };

    if ext == "pdf" || m == "application/pdf" {
        let (fg, bg) = pair((220, 38, 38), (254, 242, 242), (248, 113, 113), (66, 30, 34));
        return ("PDF".into(), fg, bg, "PDF 文档");
    }
    if ext == "ofd" || m == "application/ofd" {
        let (fg, bg) = pair((217, 119, 6), (255, 247, 237), (251, 191, 36), (68, 45, 22));
        return ("OFD".into(), fg, bg, "OFD 电子发票");
    }
    if matches!(ext.as_str(), "zip" | "rar" | "7z" | "tar" | "gz")
        || m.contains("zip")
        || m.contains("rar")
        || m.contains("7z")
    {
        let (fg, bg) = pair((180, 83, 9), (254, 243, 199), (252, 211, 77), (64, 48, 22));
        let tag = if ext.is_empty() { "ZIP".into() } else { ext.to_ascii_uppercase() };
        return (tag, fg, bg, "压缩包");
    }
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg")
        || m.starts_with("image/")
    {
        let (fg, bg) = pair((5, 150, 105), (236, 253, 245), (52, 211, 153), (22, 56, 46));
        return ("IMG".into(), fg, bg, "图片文件");
    }
    if matches!(ext.as_str(), "xls" | "xlsx" | "csv") || m.contains("spreadsheet") || m == "text/csv" {
        let (fg, bg) = pair((22, 163, 74), (240, 253, 244), (74, 222, 128), (24, 58, 38));
        let tag = if ext == "csv" { "CSV" } else { "XLS" };
        return (tag.into(), fg, bg, "表格文档");
    }
    if matches!(ext.as_str(), "doc" | "docx") || m.contains("word") {
        let (fg, bg) = pair((37, 99, 235), (239, 246, 255), (96, 165, 250), (30, 44, 68));
        return ("DOC".into(), fg, bg, "Word 文档");
    }
    if matches!(ext.as_str(), "ppt" | "pptx") || m.contains("presentation") {
        let (fg, bg) = pair((234, 88, 12), (255, 247, 237), (251, 146, 60), (68, 38, 22));
        return ("PPT".into(), fg, bg, "演示文稿");
    }
    if ext == "xml" || m == "text/xml" || m == "application/xml" {
        let (fg, bg) = pair((79, 70, 229), (238, 242, 255), (129, 140, 248), (38, 39, 72));
        return ("XML".into(), fg, bg, "XML 文件");
    }
    if ext == "eml" || m == "message/rfc822" {
        let (fg, bg) = pair((124, 58, 237), (245, 243, 255), (167, 139, 250), (48, 35, 74));
        return ("EML".into(), fg, bg, "邮件文件");
    }
    if matches!(ext.as_str(), "txt" | "md" | "log") || m == "text/plain" {
        let (fg, bg) = pair((71, 85, 105), (241, 245, 249), (148, 163, 184), (43, 49, 60));
        return ("TXT".into(), fg, bg, "文本文档");
    }
    let tag = if !ext.is_empty() && ext.len() <= 4 && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        ext.to_ascii_uppercase()
    } else {
        "FILE".into()
    };
    let (fg, bg) = pair((71, 85, 105), (241, 245, 249), (148, 163, 184), (43, 49, 60));
    (tag, fg, bg, "附件文件")
}

fn render_attachment_badge(ui: &mut egui::Ui, tag: &str, fg: Color32, bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 8.0, bg);
    let font_size = if tag.len() >= 4 { 10.0 } else { 11.5 };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        tag,
        crate::theme::font(font_size, crate::theme::W::Bold),
        fg,
    );
}

fn render_attachments_card(
    ui: &mut egui::Ui,
    attachments: &[mail::Attachment],
    cache: &ImageCache,
    p: &ReaderPalette,
    paper_w: f32,
    att_action: &mut Option<AttachmentAction>,
    open_files: &mut Vec<std::path::PathBuf>,
    reveal_files: &mut Vec<std::path::PathBuf>,
) -> egui::Response {
    let frame = egui::Frame::new()
        .fill(p.paper)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(24, 18));
    frame
        .show(ui, |ui| {
            ui.vertical(|ui| {
                let inner_w = (paper_w - 48.0).max(180.0);
                ui.set_width(inner_w);
                ui.spacing_mut().item_spacing.y = 10.0;

                // 标题栏：附件数量、总大小与「全部保存」按钮
                let total_bytes: u64 = attachments.iter().map(|a| a.size).sum();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("附件（{}）", attachments.len()))
                            .size(14.5)
                            .strong()
                            .color(p.text_primary),
                    );
                    if total_bytes > 0 {
                        ui.label(
                            egui::RichText::new(format!("共 {}", mail::format_attachment_size(total_bytes)))
                                .size(12.0)
                                .color(p.text_muted),
                        );
                    }
                    if attachments.len() > 1 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = if cache.att_batch_busy { "保存中…" } else { "全部保存" };
                            if pill_button(
                                ui,
                                label,
                                !cache.att_batch_busy,
                                p.accent,
                                p.accent_soft,
                                p.btn_hover,
                            )
                            .clicked()
                            {
                                *att_action = Some(AttachmentAction::SaveAll);
                            }
                            if cache.att_batch_busy {
                                ui.spinner();
                            }
                        });
                    }
                });

                if let Some((is_err, msg, saved_dir)) = &cache.att_batch_status {
                    ui.horizontal_wrapped(|ui| {
                        let col = if *is_err { p.danger } else { p.positive };
                        ui.label(egui::RichText::new(msg).size(12.0).color(col));
                        if let Some(dir) = saved_dir {
                            if pill_button(ui, "打开文件夹", true, p.accent, p.accent_soft, p.btn_hover).clicked() {
                                open_files.push(dir.clone());
                            }
                        }
                    });
                }

                // 逐项附件卡片
                for (idx, att) in attachments.iter().enumerate() {
                    let (tag, fg, bg, kind_label) = attachment_badge_style(&att.filename, &att.mime, p.dark);
                    let status = cache.att_entries.get(&idx);
                    let executable = mail::is_executable_attachment(&att.filename);
                    let saved_exists = match status {
                        Some(AttachmentStatus::Saved { path, .. }) if path.exists() => Some(path.clone()),
                        _ => None,
                    };
                    let downloading = matches!(status, Some(AttachmentStatus::Downloading));

                    egui::Frame::new()
                        .fill(p.subcard)
                        .stroke(Stroke::new(1.0_f32, p.border))
                        .corner_radius(9.0)
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_min_width((inner_w - 26.0).max(160.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                render_attachment_badge(ui, &tag, fg, bg);

                                let actions_w = if downloading {
                                    96.0
                                } else if saved_exists.is_some() {
                                    168.0
                                } else if executable {
                                    156.0
                                } else {
                                    118.0
                                };
                                let info_w = (inner_w - 26.0 - 38.0 - 24.0 - actions_w).max(110.0);

                                ui.vertical(|ui| {
                                    ui.set_width(info_w);
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&att.filename)
                                                .size(13.0)
                                                .strong()
                                                .color(p.text_primary),
                                        )
                                        .selectable(true)
                                        .wrap(),
                                    )
                                    .on_hover_text(format!("{}\n类型：{}", att.filename, att.mime));
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{kind_label} · {}",
                                            mail::format_attachment_size(att.size)
                                        ))
                                        .size(11.5)
                                        .color(p.text_muted),
                                    );
                                    match status {
                                        Some(AttachmentStatus::Saved { path, note }) => {
                                            ui.label(egui::RichText::new(note).size(11.5).color(p.positive))
                                                .on_hover_text(path.display().to_string());
                                        }
                                        Some(AttachmentStatus::Failed(err)) => {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(err).size(11.5).color(p.danger),
                                                )
                                                .wrap(),
                                            );
                                        }
                                        _ => {}
                                    }
                                });

                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if downloading {
                                        ui.label(egui::RichText::new("下载中…").size(12.0).color(p.text_muted));
                                        ui.spinner();
                                    } else {
                                        if pill_button(ui, "另存为", true, p.text_body, p.btn_bg, p.btn_hover).clicked() {
                                            *att_action = Some(AttachmentAction::SaveAs(idx));
                                        }
                                        if let Some(saved_path) = &saved_exists {
                                            if pill_button(ui, "定位", true, p.text_body, p.btn_bg, p.btn_hover)
                                                .on_hover_text(saved_path.display().to_string())
                                                .clicked()
                                            {
                                                reveal_files.push(saved_path.clone());
                                            }
                                            if !executable
                                                && pill_button(ui, "打开", true, p.accent, p.accent_soft, p.btn_hover)
                                                    .clicked()
                                            {
                                                open_files.push(saved_path.clone());
                                            }
                                        } else if executable {
                                            if pill_button(ui, "下载并定位", true, p.accent, p.accent_soft, p.btn_hover)
                                                .on_hover_text("可执行/脚本类文件将下载并在文件夹中定位，不会直接运行")
                                                .clicked()
                                            {
                                                *att_action = Some(AttachmentAction::DownloadAndReveal(idx));
                                            }
                                        } else if pill_button(ui, "打开", true, p.accent, p.accent_soft, p.btn_hover)
                                            .on_hover_text("下载到「下载\\岛仔邮件附件」并用默认应用打开")
                                            .clicked()
                                        {
                                            *att_action = Some(AttachmentAction::DownloadAndOpen(idx));
                                        }
                                    }
                                });
                            });
                        });
                }
            });
        })
        .response
}

impl App {
    /// 打开「写邮件」或「回复邮件」独立窗口。
    pub(crate) fn open_mail_composer(&mut self, reply_to: Option<&mail::Item>) {
        if !self.module_on(crate::app::MAIL_PAGE) {
            return;
        }
        let default_from = reply_to
            .and_then(|item| {
                self.mail
                    .accounts
                    .iter()
                    .find(|a| a.email.eq_ignore_ascii_case(&item.account))
                    .map(|a| a.email.clone())
            })
            .or_else(|| self.mail.accounts.iter().find(|a| a.enabled).map(|a| a.email.clone()))
            .or_else(|| self.mail.accounts.first().map(|a| a.email.clone()))
            .unwrap_or_default();

        let mut c = crate::app::MailComposeState {
            open: true,
            focus: true,
            reply_mode: reply_to.is_some(),
            from_email: default_from,
            ..Default::default()
        };

        if let Some(raw) = reply_to {
            let meta = mail::reply_meta(&raw.account, raw.uid);
            c.to = meta
                .as_ref()
                .map(|m| m.reply_addr.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| raw.from.contains('@').then(|| raw.from.trim().to_string()))
                .unwrap_or_default();
            c.in_reply_to = meta.and_then(|m| (!m.message_id.is_empty()).then_some(m.message_id));

            let subj = raw.subject.trim();
            let lower = subj.to_ascii_lowercase();
            c.subject = if lower.starts_with("re:") || subj.starts_with("回复:") || subj.starts_with("回复：") {
                subj.to_string()
            } else {
                format!("Re: {subj}")
            };

            let excerpt: String = raw
                .summary
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(10)
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            let excerpt: String = excerpt.chars().take(600).collect();
            c.body = format!(
                "\n\n-------- 原始邮件 --------\n发件人：{}\n时间：{}\n主题：{}\n\n{}",
                raw.from, raw.time, raw.subject, excerpt
            );
        }

        self.mail.compose = c;
    }

    fn mail_compose_ui(&mut self, ctx: &egui::Context) {
        if !self.mail.compose.open {
            return;
        }
        // 轮询后台发送结果
        if let Some(rx) = &self.mail.compose.rx {
            ctx.request_repaint_after(Duration::from_millis(80));
            if let Ok(result) = rx.try_recv() {
                self.mail.compose.rx = None;
                self.mail.compose.sending = false;
                match result {
                    Ok(ok_msg) => {
                        self.mail.compose.open = false;
                        self.mail.compose.status.clear();
                        self.mail.compose.status_error = false;
                        self.say(&ok_msg);
                        ctx.request_repaint();
                        return;
                    }
                    Err(err) => {
                        self.mail.compose.status = err;
                        self.mail.compose.status_error = true;
                        ctx.request_repaint();
                    }
                }
            }
        }

        let accounts: Vec<mail::Account> = self
            .mail
            .accounts
            .iter()
            .filter(|a| a.provider != mail::Provider::Microsoft)
            .cloned()
            .collect();
        if !accounts.is_empty()
            && !accounts.iter().any(|a| a.email.eq_ignore_ascii_case(&self.mail.compose.from_email))
        {
            self.mail.compose.from_email = accounts
                .iter()
                .find(|a| a.enabled)
                .or_else(|| accounts.first())
                .map(|a| a.email.clone())
                .unwrap_or_default();
        }

        let default_dark = self.settings.settings_theme.dark(crate::settings_theme::system_dark(ctx));
        let dark = self.mail.reader_images.dark_override.unwrap_or(default_dark);
        let p = ReaderPalette::of(dark);
        let title = if self.mail.compose.reply_mode { "回复邮件 · 岛仔" } else { "写邮件 · 岛仔" };
        let focus = std::mem::take(&mut self.mail.compose.focus);
        let mut close = false;
        let mut do_send = false;

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("daozai-mail-compose"),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size([640.0, 560.0])
                .with_min_inner_size([480.0, 420.0]),
            |ctx, _| {
                let mut style = (*ctx.style()).clone();
                style.visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
                style.visuals.panel_fill = p.canvas;
                style.visuals.window_fill = p.paper;
                style.visuals.extreme_bg_color = p.subcard;
                style.visuals.hyperlink_color = p.accent;
                ctx.set_style(style);
                ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
                    egui::SystemTheme::Dark
                } else {
                    egui::SystemTheme::Light
                }));
                if focus {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                close = ctx.input(|i| i.viewport().close_requested());
                if !self.mail.compose.sending
                    && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter))
                {
                    do_send = true;
                }

                egui::TopBottomPanel::top("mail-compose-top")
                    .frame(
                        egui::Frame::new()
                            .fill(p.header_bg)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .inner_margin(egui::Margin::symmetric(20, 12)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            let heading = if self.mail.compose.reply_mode { "回复邮件" } else { "写新邮件" };
                            ui.label(egui::RichText::new(heading).size(16.5).strong().color(p.text_primary));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if pill_button(ui, "关闭", !self.mail.compose.sending, p.text_body, p.btn_bg, p.btn_hover).clicked() {
                                    close = true;
                                }
                                let can_send = !self.mail.compose.sending && !accounts.is_empty();
                                let send_label = if self.mail.compose.sending { "发送中…" } else { "发送邮件" };
                                if pill_button(ui, send_label, can_send, Color32::WHITE, p.accent, p.accent).clicked() {
                                    do_send = true;
                                }
                                if self.mail.compose.sending {
                                    ui.spinner();
                                }
                            });
                        });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.canvas).inner_margin(egui::Margin::symmetric(20, 16)))
                    .show(ctx, |ui| {
                        egui::Frame::new()
                            .fill(p.paper)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(12.0)
                            .inner_margin(egui::Margin::symmetric(20, 16))
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 10.0;
                                    let field_w = (ui.available_width() - 72.0).max(160.0);

                                    // 发件人选择（从已添加的邮箱中任选一个）
                                    ui.horizontal(|ui| {
                                        ui.add_sized([58.0, 26.0], egui::Label::new(egui::RichText::new("发件人").size(13.0).color(p.text_muted)));
                                        if accounts.is_empty() {
                                            ui.label(egui::RichText::new("还没有可用邮箱，请先在设置中添加邮箱").size(13.0).color(p.danger));
                                        } else {
                                            let selected_label = accounts
                                                .iter()
                                                .find(|a| a.email.eq_ignore_ascii_case(&self.mail.compose.from_email))
                                                .map(|a| format!("{} ({})", a.email, a.provider.label()))
                                                .unwrap_or_else(|| self.mail.compose.from_email.clone());
                                            egui::ComboBox::from_id_salt("mail-compose-from")
                                                .width(field_w)
                                                .selected_text(selected_label)
                                                .show_ui(ui, |ui| {
                                                    for acc in &accounts {
                                                        let text = format!("{} ({})", acc.email, acc.provider.label());
                                                        let selected = acc.email.eq_ignore_ascii_case(&self.mail.compose.from_email);
                                                        if ui.selectable_label(selected, text).clicked() {
                                                            self.mail.compose.from_email = acc.email.clone();
                                                        }
                                                    }
                                                });
                                        }
                                    });

                                    ui.horizontal(|ui| {
                                        ui.add_sized([58.0, 28.0], egui::Label::new(egui::RichText::new("收件人").size(13.0).color(p.text_muted)));
                                        ui.add_enabled(
                                            !self.mail.compose.sending,
                                            egui::TextEdit::singleline(&mut self.mail.compose.to)
                                                .desired_width(field_w)
                                                .hint_text("收件人邮箱，多个地址用逗号分隔"),
                                        );
                                    });

                                    ui.horizontal(|ui| {
                                        ui.add_sized([58.0, 28.0], egui::Label::new(egui::RichText::new("抄送").size(13.0).color(p.text_muted)));
                                        ui.add_enabled(
                                            !self.mail.compose.sending,
                                            egui::TextEdit::singleline(&mut self.mail.compose.cc)
                                                .desired_width(field_w)
                                                .hint_text("可选，多个地址用逗号分隔"),
                                        );
                                    });

                                    ui.horizontal(|ui| {
                                        ui.add_sized([58.0, 28.0], egui::Label::new(egui::RichText::new("主题").size(13.0).color(p.text_muted)));
                                        ui.add_enabled(
                                            !self.mail.compose.sending,
                                            egui::TextEdit::singleline(&mut self.mail.compose.subject)
                                                .desired_width(field_w)
                                                .hint_text("输入邮件主题"),
                                        );
                                    });

                                    let (div, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                                    ui.painter().rect_filled(div, 0.0, p.divider);

                                    let body_h = (ui.available_height() - 34.0).max(160.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("mail-compose-body-scroll")
                                        .max_height(body_h)
                                        .show(ui, |ui| {
                                            ui.add_enabled(
                                                !self.mail.compose.sending,
                                                egui::TextEdit::multiline(&mut self.mail.compose.body)
                                                    .desired_width(ui.available_width())
                                                    .min_size(egui::vec2(ui.available_width(), body_h - 4.0))
                                                    .hint_text("输入邮件正文（Ctrl+Enter 快捷发送）"),
                                            );
                                        });

                                    ui.horizontal_wrapped(|ui| {
                                        if !self.mail.compose.status.is_empty() {
                                            let col = if self.mail.compose.status_error { p.danger } else { p.positive };
                                            ui.label(egui::RichText::new(&self.mail.compose.status).size(12.0).color(col));
                                        } else {
                                            ui.label(egui::RichText::new("支持 Ctrl + Enter 快捷发送；Gmail 走 HTTPS API，其余邮箱走 SMTP 加密发送。").size(11.5).color(p.text_muted));
                                        }
                                    });
                                });
                            });
                    });
            },
        );

        if do_send && !self.mail.compose.sending {
            let selected = accounts
                .into_iter()
                .find(|a| a.email.eq_ignore_ascii_case(&self.mail.compose.from_email));
            match selected {
                None => {
                    self.mail.compose.status = "请先选择发件人邮箱".into();
                    self.mail.compose.status_error = true;
                }
                Some(account) => {
                    let draft = crate::mail_send::OutgoingMail {
                        to: self.mail.compose.to.clone(),
                        cc: self.mail.compose.cc.clone(),
                        subject: self.mail.compose.subject.clone(),
                        body: self.mail.compose.body.clone(),
                        in_reply_to: self.mail.compose.in_reply_to.clone(),
                    };
                    if let Err(err) = crate::mail_send::parse_recipients(&draft.to).and_then(|list| {
                        if list.is_empty() { Err("请填写至少一个收件人邮箱地址".into()) } else { Ok(()) }
                    }).and_then(|_| crate::mail_send::parse_recipients(&draft.cc).map(|_| ()))
                    .and_then(|_| if draft.subject.trim().is_empty() { Err("请填写邮件主题".into()) } else { Ok(()) }) {
                        self.mail.compose.status = err;
                        self.mail.compose.status_error = true;
                    } else {
                        self.mail.compose.sending = true;
                        self.mail.compose.status = format!("正在通过 {} 发送…", account.email);
                        self.mail.compose.status_error = false;
                        let (tx, rx) = mpsc::channel();
                        self.mail.compose.rx = Some(rx);
                        let ctx_send = ctx.clone();
                        let _ = std::thread::Builder::new()
                            .name("daozai-mail-send".into())
                            .spawn(move || {
                                let res = crate::mail_send::send(&account, &draft);
                                let _ = tx.send(res);
                                ctx_send.request_repaint();
                            });
                    }
                }
            }
            ctx.request_repaint();
        }

        if close {
            self.mail.compose.open = false;
            self.mail.compose.sending = false;
            self.mail.compose.rx = None;
            ctx.request_repaint();
        }
    }

    pub fn mail_reader_ui(&mut self, ctx: &egui::Context) {
        if !self.module_on(crate::app::MAIL_PAGE) {
            return;
        }
        self.mail_compose_ui(ctx);
        let Some(raw) = self.mail.reading.clone() else {
            self.mail.reader_images.clear();
            return;
        };
        let hidden = self.mail_code_hidden(&raw);
        let item = self.display_mail(&raw);
        let folder = if self.mail.manage.reader_trash { Folder::Trash } else { Folder::Inbox };
        let physical_folder = if !self.settings.mail_sync_operations { Folder::Inbox } else { folder };
        let account = self.mail.accounts.iter().find(|a| a.email.eq_ignore_ascii_case(&raw.account)).cloned();

        self.mail.reader_images.sync_mail(&raw.account, raw.uid, folder);
        let blocks = self.mail.reader_images.blocks_for(&item);
        let has_images = blocks.iter().any(|b| matches!(b, Block::Image(_)));
        self.mail.reader_images.drain(ctx);
        let (mut open_files, mut reveal_files) = self.mail.reader_images.drain_attachments(ctx);
        if has_images {
            self.mail.reader_images.ensure_started(ctx, account.clone(), physical_folder, raw.uid, blocks.as_ref());
        }

        let mut reveal = false;
        let focus = std::mem::take(&mut self.mail.reader_focus);
        let (mut close, mut link) = (false, None);
        let mut toggle = None;
        let mut action = None;
        let mut toggle_images = false;
        let mut retry_images = false;
        let mut toggle_theme = false;
        let mut reply_clicked = false;
        let mut att_action: Option<AttachmentAction> = None;
        let mut jump_to_attachments = false;
        let do_scroll_attachments = std::mem::take(&mut self.mail.reader_images.scroll_to_attachments);
        let ready = self.mail_reader_ready(&raw, folder);
        let seen = self.mail_seen(&raw, folder) == Some(true);
        let loading_imgs = self.mail.reader_images.loading_count();
        let failed_imgs = self.mail.reader_images.failed_count();
        let att_busy = self.mail.reader_images.att_busy();
        let default_dark = self.settings.settings_theme.dark(crate::settings_theme::system_dark(ctx));
        let dark = self.mail.reader_images.dark_override.unwrap_or(default_dark);
        let p = ReaderPalette::of(dark);

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("daozai-mail-reader"),
            egui::ViewportBuilder::default()
                .with_title("邮件全文 · 岛仔")
                .with_inner_size([760.0, 680.0])
                .with_min_inner_size([520.0, 420.0]),
            |ctx, _| {
                let mut style = (*ctx.style()).clone();
                style.visuals = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
                style.visuals.panel_fill = p.canvas;
                style.visuals.window_fill = p.paper;
                style.visuals.extreme_bg_color = p.subcard;
                style.visuals.hyperlink_color = p.accent;
                style.spacing.scroll.floating = true;
                style.spacing.scroll.bar_width = 6.0;
                style.spacing.scroll.handle_min_length = 28.0;
                style.visuals.widgets.inactive.bg_fill = if dark {
                    Color32::from_white_alpha(46)
                } else {
                    Color32::from_black_alpha(48)
                };
                style.visuals.widgets.hovered.bg_fill = if dark {
                    Color32::from_white_alpha(86)
                } else {
                    Color32::from_black_alpha(88)
                };
                ctx.set_style(style);
                ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
                    egui::SystemTheme::Dark
                } else {
                    egui::SystemTheme::Light
                }));

                if focus {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                close = ctx.input(|i| i.viewport().close_requested());
                if raw.code.is_some() {
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
                if loading_imgs > 0 || att_busy {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }

                // 顶部信息卡片：头像、主题、元数据与简洁胶囊工具栏。
                egui::TopBottomPanel::top("mail-reader-top")
                    .frame(
                        egui::Frame::new()
                            .fill(p.header_bg)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .inner_margin(egui::Margin::symmetric(24, 16)),
                    )
                    .show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        ui.horizontal_top(|ui| {
                            sender_avatar(ui, &item.from);
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&item.subject)
                                            .size(18.5)
                                            .strong()
                                            .color(p.text_primary),
                                    )
                                    .selectable(true)
                                    .wrap(),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.label(egui::RichText::new(&item.from).size(12.5).strong().color(p.text_body));
                                    ui.label(egui::RichText::new("·").size(12.0).color(p.text_muted));
                                    ui.label(egui::RichText::new(&item.time).size(12.0).color(p.text_muted));
                                    egui::Frame::new()
                                        .fill(p.subcard)
                                        .stroke(Stroke::new(1.0_f32, p.border))
                                        .corner_radius(5.0)
                                        .inner_margin(egui::Margin::symmetric(6, 1))
                                        .show(ui, |ui| {
                                            ui.label(egui::RichText::new(&item.account).size(11.0).color(p.text_muted));
                                        });
                                    if !item.attachments.is_empty() {
                                        egui::Frame::new()
                                            .fill(p.accent_soft)
                                            .corner_radius(5.0)
                                            .inner_margin(egui::Margin::symmetric(6, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("附件 {}", item.attachments.len()))
                                                        .size(11.0)
                                                        .strong()
                                                        .color(p.accent),
                                                );
                                            });
                                    }
                                });
                            });
                        });

                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if pill_button(ui, "回复", true, p.accent, p.accent_soft, p.btn_hover).clicked() {
                                reply_clicked = true;
                            }
                            if folder == Folder::Trash {
                                if pill_button(ui, "恢复到收件箱", ready, p.accent, p.accent_soft, p.btn_hover).clicked() {
                                    action = Some(crate::mail_manage::Action::Move { uid: raw.uid });
                                }
                            } else {
                                let read_label = if seen { "标为未读" } else { "标为已读" };
                                if pill_button(ui, read_label, ready, p.text_primary, p.btn_bg, p.btn_hover).clicked() {
                                    action = Some(crate::mail_manage::Action::Read { uid: raw.uid, seen: !seen });
                                }
                                if pill_button(ui, "移到回收站", ready, p.danger, p.danger_soft, p.btn_hover).clicked() {
                                    action = Some(crate::mail_manage::Action::Move { uid: raw.uid });
                                }
                            }
                            if has_images {
                                let img_label = if self.mail.reader_images.show_images { "隐藏图片" } else { "显示图片" };
                                if pill_button(ui, img_label, true, p.text_body, p.btn_bg, p.btn_hover).clicked() {
                                    toggle_images = true;
                                }
                                if self.mail.reader_images.show_images && failed_imgs > 0
                                    && pill_button(ui, "重试图片", true, p.accent, p.accent_soft, p.btn_hover).clicked()
                                {
                                    retry_images = true;
                                }
                                if self.mail.reader_images.show_images && loading_imgs > 0 {
                                    ui.label(egui::RichText::new(format!("加载图片中（{loading_imgs}）…")).size(11.5).color(p.text_muted));
                                }
                            }
                            if !item.attachments.is_empty()
                                && pill_button(
                                    ui,
                                    &format!("查看附件（{}）", item.attachments.len()),
                                    true,
                                    p.accent,
                                    p.accent_soft,
                                    p.btn_hover,
                                )
                                .clicked()
                            {
                                jump_to_attachments = true;
                            }
                            let theme_label = if dark { "浅色纸张" } else { "深色模式" };
                            if pill_button(ui, theme_label, true, p.text_muted, p.btn_bg, p.btn_hover).clicked() {
                                toggle_theme = true;
                            }
                            if !self.mail.manage.message.is_empty() {
                                ui.label(egui::RichText::new(&self.mail.manage.message).size(11.5).color(p.text_muted));
                            }
                        });

                        if let Some(event) = &item.meeting {
                            egui::Frame::new()
                                .fill(p.accent_soft)
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(12, 7))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new(format!("日程 · {} · {}", event.at, event.title)).size(12.5).color(p.text_primary));
                                        let label = if self.mail_event_ignored(event) { "恢复日程" } else { "忽略日程" };
                                        if pill_button(ui, label, true, p.accent, p.paper, p.btn_hover).clicked() {
                                            toggle = Some(event.clone());
                                        }
                                    });
                                });
                        }
                        if hidden {
                            egui::Frame::new()
                                .fill(p.subcard)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(egui::RichText::new("验证码已隐藏，相关链接与图片暂时隐藏。").size(12.5).color(p.text_muted));
                                        if pill_button(ui, "查看验证码与正文 15 秒", true, p.accent, p.accent_soft, p.btn_hover).clicked() {
                                            reveal = true;
                                        }
                                    });
                                });
                        }
                    });

                // 居中纸张阅读区。
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(p.canvas).inner_margin(egui::Margin::ZERO))
                    .show(ctx, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(("mail-reader-body", &item.account, item.uid))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                egui::Frame::new()
                                    .fill(Color32::TRANSPARENT)
                                    .inner_margin(egui::Margin::symmetric(0, 18))
                                    .show(ui, |ui| {
                                        let avail = ui.available_width();
                                        let paper_w = (avail - 40.0).clamp(240.0, 740.0);
                                        let side_pad = ((avail - paper_w) / 2.0).max(20.0);
                                        ui.horizontal_top(|ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            ui.add_space(side_pad);
                                            ui.vertical(|ui| {
                                                ui.set_width(paper_w);
                                                ui.spacing_mut().item_spacing.y = 12.0;
                                                egui::Frame::new()
                                                    .fill(p.paper)
                                                    .stroke(Stroke::new(1.0_f32, p.border))
                                                    .corner_radius(12.0)
                                                    .inner_margin(egui::Margin::symmetric(28, 24))
                                                    .show(ui, |ui| {
                                                        ui.vertical(|ui| {
                                                            ui.set_width((paper_w - 56.0).max(180.0));
                                                            ui.spacing_mut().item_spacing.y = 6.0;
                                                            ui.spacing_mut().indent = 16.0;
                                                            if blocks.is_empty() && item.attachments.is_empty() {
                                                                ui.label(egui::RichText::new("（这封邮件没有正文）").size(14.0).color(p.text_muted));
                                                            } else if blocks.is_empty() {
                                                                ui.label(egui::RichText::new("（正文为空，详情请见下方附件）").size(14.0).color(p.text_muted));
                                                            } else {
                                                                for (index, block) in blocks.iter().enumerate() {
                                                                    match block {
                                                                        Block::Line(line) => render_reader_line(ui, index, line, &p),
                                                                        Block::Image(img) => render_reader_image(ui, img, &self.mail.reader_images, &p, &mut link),
                                                                        Block::Table(table) => render_reader_table(ui, index, table, &p),
                                                                        Block::Link(l) => render_reader_link(ui, l, &p, &mut link),
                                                                        Block::Metrics(cards) => render_metric_cards(ui, cards, &p),
                                                                    }
                                                                }
                                                            }
                                                            if !item.links.is_empty() {
                                                                ui.add_space(14.0);
                                                                let (div, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
                                                                ui.painter().rect_filled(div, 0.0, p.divider);
                                                                ui.add_space(8.0);
                                                                egui::CollapsingHeader::new(
                                                                    egui::RichText::new(format!("邮件中的全部链接（{}）", item.links.len()))
                                                                        .size(12.5)
                                                                        .color(p.text_muted),
                                                                )
                                                                .id_salt(("mail-reader-links", &item.account, item.uid))
                                                                .default_open(false)
                                                                .show(ui, |ui| {
                                                                    ui.spacing_mut().item_spacing.y = 4.0;
                                                                    for target in &item.links {
                                                                        if ui.link(egui::RichText::new(&target.label).size(12.5).color(p.accent))
                                                                            .on_hover_text(&target.url)
                                                                            .clicked()
                                                                        {
                                                                            link = Some(target.url.clone());
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                        });
                                                    });
                                                if !item.attachments.is_empty() {
                                                    let resp = render_attachments_card(
                                                        ui,
                                                        &item.attachments,
                                                        &self.mail.reader_images,
                                                        &p,
                                                        paper_w,
                                                        &mut att_action,
                                                        &mut open_files,
                                                        &mut reveal_files,
                                                    );
                                                    if do_scroll_attachments {
                                                        resp.scroll_to_me(Some(egui::Align::TOP));
                                                    }
                                                }
                                            });
                                        });
                                    });
                            });
                    });
            },
        );

        if jump_to_attachments {
            self.mail.reader_images.scroll_to_attachments = true;
            ctx.request_repaint();
        }
        if let Some(act) = att_action {
            match act {
                AttachmentAction::DownloadAndOpen(idx) => {
                    if let Some(att) = item.attachments.get(idx).cloned() {
                        self.mail.reader_images.start_single_attachment(
                            ctx,
                            account.clone(),
                            physical_folder,
                            raw.uid,
                            idx,
                            att,
                            false,
                            true,
                            false,
                        );
                    }
                }
                AttachmentAction::DownloadAndReveal(idx) => {
                    if let Some(att) = item.attachments.get(idx).cloned() {
                        self.mail.reader_images.start_single_attachment(
                            ctx,
                            account.clone(),
                            physical_folder,
                            raw.uid,
                            idx,
                            att,
                            false,
                            false,
                            true,
                        );
                    }
                }
                AttachmentAction::SaveAs(idx) => {
                    if let Some(att) = item.attachments.get(idx).cloned() {
                        self.mail.reader_images.start_single_attachment(
                            ctx,
                            account.clone(),
                            physical_folder,
                            raw.uid,
                            idx,
                            att,
                            true,
                            false,
                            false,
                        );
                    }
                }
                AttachmentAction::SaveAll => {
                    self.mail.reader_images.start_batch_attachments(
                        ctx,
                        account.clone(),
                        physical_folder,
                        raw.uid,
                        item.attachments.clone(),
                    );
                }
            }
            ctx.request_repaint();
        }
        for path in open_files {
            self.pending.push(Cmd::Open(path));
            ctx.request_repaint();
        }
        for path in reveal_files {
            self.pending.push(Cmd::Reveal(path));
            ctx.request_repaint();
        }
        if reply_clicked {
            self.open_mail_composer(Some(&raw));
            ctx.request_repaint();
        }
        if toggle_theme {
            self.mail.reader_images.dark_override = Some(!dark);
            ctx.request_repaint();
        }
        if toggle_images {
            self.mail.reader_images.show_images = !self.mail.reader_images.show_images;
            ctx.request_repaint();
        }
        if retry_images {
            self.mail.reader_images.reset_entries();
            ctx.request_repaint();
        }
        if let Some(action) = action.filter(|_| self.mail_reader_ready(&raw, folder)) {
            self.mail_manage_request(Some(&raw.account), folder, action);
            ctx.request_repaint();
        }
        if reveal {
            self.reveal_mail_code(&raw);
            ctx.request_repaint();
        }
        if let Some(event) = toggle {
            self.toggle_mail_event(&event);
        }
        if close {
            self.mail.reading = None;
            self.mail.reader_images.clear();
        }
        if let Some(url) = link {
            self.pending.push(Cmd::OpenUrl(url));
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_1x1_gif89a_with_transparency_and_opaque_pixel() {
        let gif: &[u8] = &[
            b'G', b'I', b'F', b'8', b'9', b'a',
            2, 0, 1, 0,
            0x80, 0, 0,
            255, 0, 0,
            0, 0, 255,
            0x21, 0xF9, 4, 0x01, 0, 0, 1, 0,
            0x2C, 0, 0, 0, 0, 2, 0, 1, 0, 0,
            2,
            2, 0x44, 0x0A, 0,
            0x3B,
        ];
        let decoded = decode_image_bytes(gif).expect("GIF89a 首帧应解码成功");
        match decoded {
            DecodedImage::Raster { width, height, rgba, has_alpha } => {
                assert_eq!((width, height), (2, 1));
                assert!(has_alpha);
                assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
                assert_eq!(&rgba[4..8], &[0, 0, 0, 0]);
            }
            _ => panic!("expected raster"),
        }
    }

    #[test]
    fn decodes_base64_data_uri_png() {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        use base64::Engine;
        let uri = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&buf));
        let raw = decode_data_uri(&uri).unwrap();
        match decode_image_bytes(&raw).unwrap() {
            DecodedImage::Raster { width, height, rgba, has_alpha } => {
                assert_eq!((width, height), (2, 2));
                assert!(!has_alpha);
                assert_eq!(&rgba[0..4], &[10, 20, 30, 255]);
            }
            _ => panic!("expected raster"),
        }
    }

    #[test]
    fn paper_blocks_and_metric_cards_stack_vertically() {
        let ctx = egui::Context::default();
        let p = ReaderPalette::of(false);
        let lines = vec![
            mail_format::Line { kind: Kind::Title, text: "FirstTitleLine".into(), rich: false },
            mail_format::Line { kind: Kind::Body, text: "SecondBodyParagraph".into(), rich: false },
        ];
        let cards = vec![
            MetricCard { label: "MetricLabelA".into(), value: "66".into(), delta: Some("- 15".into()) },
            MetricCard { label: "MetricLabelB".into(), value: "2".into(), delta: Some("- 0".into()) },
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 680.0))),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let avail = ui.available_width();
                let paper_w = (avail - 40.0).clamp(240.0, 740.0);
                let side_pad = ((avail - paper_w) / 2.0).max(20.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(side_pad);
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(28, 24)).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((paper_w - 56.0).max(180.0));
                            for (idx, line) in lines.iter().enumerate() {
                                render_reader_line(ui, idx, line, &p);
                            }
                            render_metric_cards(ui, &cards, &p);
                        });
                    });
                });
            });
        });
        let rect_of = |needle: &str| -> egui::Rect {
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains(needle) => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("未找到文本 {needle}"))
        };
        let title_r = rect_of("FirstTitleLine");
        let body_r = rect_of("SecondBodyParagraph");
        assert!(body_r.top() >= title_r.bottom() - 1.0, "正文必须排在标题下方，不能横排：{title_r:?} vs {body_r:?}");
        assert!((body_r.left() - title_r.left()).abs() < 4.0, "正文左边缘应与标题对齐：{title_r:?} vs {body_r:?}");

        let lbl_a = rect_of("MetricLabelA");
        let val_a = rect_of("66");
        let del_a = rect_of("- 15");
        assert!(val_a.top() >= lbl_a.bottom() - 1.0 && del_a.top() >= val_a.bottom() - 1.0,
            "指标卡片内部必须纵向排列：{lbl_a:?} / {val_a:?} / {del_a:?}");
    }

    #[test]
    fn renders_attachments_card_with_filenames_and_safe_actions() {
        let ctx = egui::Context::default();
        crate::theme::load_fonts(&ctx);
        let p = ReaderPalette::of(false);
        let cache = ImageCache::default();
        let attachments = vec![
            mail::Attachment {
                filename: "安徽高速通行发票.pdf".into(),
                mime: "application/pdf".into(),
                size: 128 * 1024,
                part: "2".into(),
                content_id: None,
            },
            mail::Attachment {
                filename: "电子票据.ofd".into(),
                mime: "application/ofd".into(),
                size: 42 * 1024,
                part: "3".into(),
                content_id: None,
            },
            mail::Attachment {
                filename: "tool.exe".into(),
                mime: "application/octet-stream".into(),
                size: 1024,
                part: "4".into(),
                content_id: None,
            },
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(760.0, 680.0))),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut action = None;
                let mut open_files = Vec::new();
                let mut reveal_files = Vec::new();
                render_attachments_card(
                    ui,
                    &attachments,
                    &cache,
                    &p,
                    680.0,
                    &mut action,
                    &mut open_files,
                    &mut reveal_files,
                );
            });
        });
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        let has = |needle: &str| texts.iter().any(|t| t.contains(needle));
        assert!(has("附件（3）"), "应显示附件总数：{texts:?}");
        assert!(has("全部保存"), "多个附件时应显示全部保存按钮：{texts:?}");
        assert!(has("安徽高速通行发票.pdf"), "应渲染 PDF 文件名：{texts:?}");
        assert!(has("电子票据.ofd"), "应渲染 OFD 文件名：{texts:?}");
        assert!(has("打开"), "普通文档附件应提供打开按钮：{texts:?}");
        assert!(has("另存为"), "附件应提供另存为按钮：{texts:?}");
        assert!(has("下载并定位"), "可执行附件应提供安全的下载并定位按钮：{texts:?}");
    }
}
