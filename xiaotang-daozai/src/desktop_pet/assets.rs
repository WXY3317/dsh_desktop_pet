use super::*;

// ---- 素材扫描与系统状态读取 ----

pub fn find_assets_characters_dir(custom: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        cands.push(PathBuf::from(trimmed));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("assets").join("characters"));
            if let Some(p1) = dir.parent() {
                cands.push(p1.join("assets").join("characters"));
                if let Some(p2) = p1.parent() {
                    cands.push(p2.join("assets").join("characters"));
                    cands.push(p2.join("dsh_codex").join("assets").join("characters"));
                    if let Some(p3) = p2.parent() {
                        cands.push(p3.join("assets").join("characters"));
                        cands.push(p3.join("dsh_codex").join("assets").join("characters"));
                    }
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        cands.push(cwd.join("assets").join("characters"));
        if let Some(parent) = cwd.parent() {
            cands.push(parent.join("assets").join("characters"));
            cands.push(parent.join("dsh_codex").join("assets").join("characters"));
        }
    }
    cands.push(PathBuf::from(r"G:\dsh_codex\xiaotang-daozai\assets\characters"));
    cands.push(PathBuf::from(r"G:\dsh_codex\dsh_codex\assets\characters"));
    cands.into_iter().find(|p| p.is_dir())
}

fn read_body_box(char_dir: &Path) -> [f32; 4] {
    for rel in ["videos/manifest.json", "manifest.json"] {
        let p = char_dir.join(rel);
        if let Ok(raw) = std::fs::read_to_string(&p) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(arr) = v.get("body_box").and_then(|x| x.as_array()) {
                    if arr.len() == 4 {
                        let vals: Vec<f32> = arr.iter().filter_map(|n| n.as_f64().map(|f| f as f32)).collect();
                        if vals.len() == 4 && vals[0] < vals[2] && vals[1] < vals[3] {
                            return [vals[0], vals[1], vals[2], vals[3]];
                        }
                    }
                }
            }
        }
    }
    DEFAULT_BODY_BOX
}

pub(super) fn scan_characters(dir: &Path) -> Vec<CharacterMeta> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let id = ent.file_name().to_string_lossy().to_string();
        let fseq_dir = path.join("frameseq");
        let mut clips: HashMap<String, Vec<ClipEntry>> = HashMap::new();
        if fseq_dir.is_dir() {
            if let Ok(cats) = std::fs::read_dir(&fseq_dir) {
                for cat_ent in cats.flatten() {
                    let cat_path = cat_ent.path();
                    if !cat_path.is_dir() {
                        continue;
                    }
                    let cat_name = cat_ent.file_name().to_string_lossy().to_string();
                    let mut entries = Vec::new();
                    if let Ok(clip_dirs) = std::fs::read_dir(&cat_path) {
                        for c_ent in clip_dirs.flatten() {
                            let c_path = c_ent.path();
                            if !c_path.is_dir() {
                                continue;
                            }
                            let mut frames: Vec<PathBuf> = std::fs::read_dir(&c_path)
                                .ok()
                                .into_iter()
                                .flatten()
                                .flatten()
                                .map(|f| f.path())
                                .filter(|p| {
                                    matches!(p.extension().and_then(|e| e.to_str()), Some("webp" | "png"))
                                })
                                .collect();
                            frames.sort();
                            if !frames.is_empty() {
                                entries.push(ClipEntry {
                                    name: c_ent.file_name().to_string_lossy().to_string(),
                                    frames,
                                });
                            }
                        }
                    }
                    entries.sort_by(|a, b| a.name.cmp(&b.name));
                    if !entries.is_empty() {
                        clips.insert(cat_name, entries);
                    }
                }
            }
        }
        if clips.is_empty() {
            continue;
        }
        let body_box = read_body_box(&path);
        let name = if id == "shenshen" {
            "深深（大蓝肥鱼）".into()
        } else {
            id.clone()
        };
        out.push(CharacterMeta {
            id,
            name,
            outfit: String::new(),
            greeting: "深海肥鱼上线啦～".into(),
            lines: HashMap::new(),
            dir: path,
            body_box,
            clips,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}
