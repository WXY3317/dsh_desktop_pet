use std::path::{Path, PathBuf};

use super::antigravity::{
    resolve_antigravity_cmd_with_candidates, resolve_antigravity_cmd,
    map_antigravity_permission_args, parse_antigravity_models_output,
    classify_antigravity_error, test_antigravity_blocking, AntigravityStreamEvent,
    parse_antigravity_stream_line, build_antigravity_prompt_text,
};
use super::config::{antigravity_model_display_label, DshProviderProfile};
use super::context::{build_prior_context_block, trim_openai_history};
use super::dsh::{
    DshLineEvent, parse_dsh_json_line, is_dsh_session_lock_or_invalid_error,
    apply_profile_api_key_fields, is_dsh_auth_error, normalize_models_endpoint,
    normalize_dsh_permission_mode, path_contains_temp_dir, resolve_dsh_workspace,
};
use super::sessions::ChatMsg;
use super::tool_status::{describe_tool_status, compact_tool_result_for_voice};
use super::workbuddy::{
    compare_version_names_desc, parse_workbuddy_activation_version, find_workbuddy_cli_in_root,
    resolve_workbuddy_cmd_with_roots, resolve_workbuddy_cmd, test_workbuddy_blocking,
    extract_workbuddy_session_id, workbuddy_status_from_value,
};
use super::workbuddy_models::{
    format_workbuddy_credits, parse_workbuddy_models_payload, read_cached_workbuddy_models,
};

#[test]
fn parse_dsh_json_events() {
    assert_eq!(
        parse_dsh_json_line(r#"{"type":"session","sessionId":"session-abc","cwd":"D:\\code"}"#),
        DshLineEvent::SessionId("session-abc".into())
    );
    assert_eq!(
        parse_dsh_json_line(r#"{"type":"text","text":"你好"}"#),
        DshLineEvent::Text("你好".into())
    );
    assert_eq!(
        parse_dsh_json_line(r#"{"type":"final","text":"完成"}"#),
        DshLineEvent::Final("完成".into())
    );
    assert_eq!(
        parse_dsh_json_line(
            r#"{"type":"status","phase":"turn_end","turn":1,"reason":{"kind":"error","error":{"message":"missing key","code":"MISSING_CREDENTIAL"}}}"#
        ),
        DshLineEvent::Error("missing key".into())
    );
    assert_eq!(
        parse_dsh_json_line(r#"{"type":"thinking","text":""}"#),
        DshLineEvent::Status("正在思考方案…".into())
    );
    assert_eq!(
        parse_dsh_json_line(
            r#"{"type":"tool_call","callId":"c1","tool":"pwsh","input":{"description":"Get CPU info","command":"Get-CimInstance"}}"#
        ),
        DshLineEvent::Status("正在执行命令：Get-CimInstance".into())
    );
    assert!(is_dsh_session_lock_or_invalid_error(
        r#"session "session-6c1732ed-1b6f-4eb6-9349-3fd98ec6148b" is already owned by an active write handle"#
    ));
}

#[test]
fn dsh_permission_and_workspace_avoid_temp_parent() {
    assert_eq!(normalize_dsh_permission_mode("danger-full-access"), "danger-full-access");
    assert_eq!(normalize_dsh_permission_mode("read-only"), "read-only");
    assert_eq!(normalize_dsh_permission_mode(""), "workspace-write");

    let temp = Path::new(r"C:\Users\13275\AppData\Local\Temp");
    assert!(path_contains_temp_dir(Path::new(r"C:\Users\13275"), temp));
    assert!(!path_contains_temp_dir(Path::new(r"C:\Users\13275\Desktop"), temp));

    if let Some(ws) = resolve_dsh_workspace("") {
        assert!(!path_contains_temp_dir(&ws, &std::env::temp_dir()));
    }
}

#[test]
fn workbuddy_version_sorting_and_activation_record_parsing() {
    assert_eq!(
        parse_workbuddy_activation_version("WB-ACTIVATION-1\n1\nhealthy\n5.12.3\n-\n0\n"),
        Some("5.12.3".to_string())
    );
    assert_eq!(parse_workbuddy_activation_version("no-version-here"), None);

    let mut vers = vec!["5.9.1", "5.12.3", "5.10.0", "10.0.1"];
    vers.sort_by(|a, b| compare_version_names_desc(a, b));
    assert_eq!(vers, vec!["10.0.1", "5.12.3", "5.10.0", "5.9.1"]);

    let mut node_vers = vec!["22.9.0-1", "22.23.4-6", "20.18.0"];
    node_vers.sort_by(|a, b| compare_version_names_desc(a, b));
    assert_eq!(node_vers, vec!["22.23.4-6", "22.9.0-1", "20.18.0"]);
}

#[test]
fn resolve_workbuddy_cli_supports_versioned_and_legacy_layouts() {
    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let unique = format!(
        "daozai-wb-resolve-test-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let base = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&base).unwrap();
    let _guard = TempDirGuard(base.clone());

    let write_cli = |root: &Path| {
        let p = root
            .join("resources")
            .join("app.asar.unpacked")
            .join("cli")
            .join("dist")
            .join("codebuddy-lite-wb.mjs");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "// mock cli").unwrap();
        p
    };

    // 1. 旧版扁平布局
    let legacy_root = base.join("legacy-wb");
    let legacy_cli = write_cli(&legacy_root);
    assert_eq!(find_workbuddy_cli_in_root(&legacy_root), Some(legacy_cli.clone()));

    // 2. 新版 versions/<ver>/ 布局：按语义版本号选最高版本（5.12.3 > 5.9.1）
    let versioned_root = base.join("versioned-wb");
    let v_old = write_cli(&versioned_root.join("versions").join("5.9.1"));
    let v_new = write_cli(&versioned_root.join("versions").join("5.12.3"));
    assert_eq!(find_workbuddy_cli_in_root(&versioned_root), Some(v_new.clone()));

    // 3. activation.record 指定活跃版本时优先命中活跃版本
    std::fs::write(
        versioned_root.join("activation.record"),
        "WB-ACTIVATION-1\n1\nhealthy\n5.9.1\n-\n0\n",
    )
    .unwrap();
    assert_eq!(find_workbuddy_cli_in_root(&versioned_root), Some(v_old.clone()));

    // 4. 自动探测传 roots、自定义引号路径、目录路径与无效路径报错
    let (_, args) =
        resolve_workbuddy_cmd_with_roots("", &[versioned_root.clone()], &[]).unwrap();
    assert_eq!(args, vec![v_old.to_string_lossy().to_string()]);

    let quoted_dir = format!("\"{}\"", legacy_root.display());
    let (_, args2) = resolve_workbuddy_cmd_with_roots(&quoted_dir, &[], &[]).unwrap();
    assert_eq!(args2, vec![legacy_cli.to_string_lossy().to_string()]);

    let missing = base.join("non-existent").join("codebuddy-lite-wb.mjs");
    assert!(resolve_workbuddy_cmd_with_roots(&missing.to_string_lossy(), &[], &[]).is_err());
}

#[test]
fn installed_workbuddy_cli_auto_detects_and_passes_self_test() {
    let Ok((_, args)) = resolve_workbuddy_cmd("") else {
        return;
    };
    if let Some(script) = args.first() {
        assert!(Path::new(script).is_file(), "resolved script should exist: {script}");
    }
    let prof = DshProviderProfile::default();
    let msg = test_workbuddy_blocking(&prof).expect("installed WorkBuddy CLI self-test should succeed");
    assert!(msg.contains("WorkBuddy"), "unexpected self-test output: {msg}");
}

#[test]
fn workbuddy_credits_formatting_and_model_payload_parsing() {
    assert_eq!(format_workbuddy_credits("x0.15"), Some("0.15x".into()));
    assert_eq!(format_workbuddy_credits("x0.00"), Some("0.00x".into()));
    assert_eq!(format_workbuddy_credits("0x"), Some("0.00x".into()));
    assert_eq!(format_workbuddy_credits("0.50x"), Some("0.50x".into()));
    assert_eq!(format_workbuddy_credits("x1.62"), Some("1.62x".into()));
    assert_eq!(format_workbuddy_credits(""), None);

    let payload = serde_json::json!({
        "agents": [{
            "name": "cli",
            "models": ["auto", "hy4std", "hy4flash-free", "deepseek-v4.1-flash", "glm-5.4"]
        }],
        "models": [
            { "id": "auto", "name": "Auto" },
            { "id": "hy4std", "name": "Hy4", "credits": "x0.29", "descriptionZh": "最新旗舰" },
            { "id": "hy4flash-free", "name": "Hy4 flash", "credits": "x0.00" },
            { "id": "deepseek-v4.1-flash", "name": "DeepSeek-V4.1-Flash", "credits": "x0.11" },
            { "id": "glm-5.4", "name": "GLM-5.4", "credits": "x0.69" },
            { "id": "fast-model", "name": "快速", "credits": "x0.15" },
            { "id": "balanced-model", "name": "均衡", "credits": "x0.50" },
            { "id": "deep-model", "name": "极致", "credits": "x1.00" },
            { "id": "completion-gf", "name": "completion-gf" },
            { "id": "kling-video-v3", "name": "Kling-Video-V3", "tags": ["text-to-video"] }
        ],
        "modelPromotions": [
            {
                "id": "expired-free",
                "enabled": true,
                "priority": 200,
                "modelIds": ["hy4flash-free"],
                "badge": { "label": "已过期", "color": "#009273" },
                "schedule": { "validFrom": "2026-11-01T00:00:00+08:00", "validUntil": "2026-12-01T00:00:00+08:00" }
            },
            {
                "id": "active-free",
                "enabled": true,
                "priority": 200,
                "modelIds": ["hy4flash-free"],
                "badge": { "label": "限时免费", "color": "#FF0000" },
                "discount": { "discountedCredits": "0x", "displayMode": "replace" },
                "schedule": { "validFrom": "2026-12-01T00:00:00+08:00", "validUntil": "2027-01-01T00:00:00+08:00" }
            },
            {
                "id": "ds-night",
                "enabled": true,
                "priority": 50,
                "modelIds": ["deepseek-v4.1-flash"],
                "badge": { "label": "夜间折扣", "color": "#009273" },
                "schedule": { "timezone": "Asia/Shanghai", "daily": [{ "start": "0:00", "end": "23:59" }] }
            }
        ],
        "modelTiers": [
            {
                "id": "tier-standard",
                "enabled": true,
                "priority": 20,
                "modelIds": ["glm-5.4"],
                "badge": { "label": "订阅优先" }
            }
        ]
    });

    let now = chrono::DateTime::parse_from_rfc3339("2026-12-10T17:30:00+08:00")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let parsed = parse_workbuddy_models_payload(&payload, now);

    let ids: Vec<&str> = parsed.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "fast-model",
            "balanced-model",
            "deep-model",
            "hy4std",
            "hy4flash-free",
            "deepseek-v4.1-flash",
            "glm-5.4",
            "auto"
        ]
    );
    // 内部补全与视频模型必须被过滤
    assert!(!ids.contains(&"completion-gf"));
    assert!(!ids.contains(&"kling-video-v3"));

    assert!(parsed[0].is_smart_tier);
    assert_eq!(parsed[0].credits, "0.15x");
    assert_eq!(parsed[2].credits, "1.00x");

    let hy4_free = parsed.iter().find(|m| m.id == "hy4flash-free").unwrap();
    assert_eq!(hy4_free.credits, "0.00x");
    assert_eq!(hy4_free.badge_label.as_deref(), Some("限时免费"));

    let ds = parsed.iter().find(|m| m.id == "deepseek-v4.1-flash").unwrap();
    assert_eq!(ds.credits, "0.11x");
    assert_eq!(ds.badge_label.as_deref(), Some("夜间折扣"));

    let glm = parsed.iter().find(|m| m.id == "glm-5.4").unwrap();
    assert_eq!(glm.credits, "0.69x");
    assert_eq!(glm.badge_label.as_deref(), Some("订阅优先"));
}

#[test]
fn cached_workbuddy_models_include_rates_and_filter_non_chat_entries() {
    let models = read_cached_workbuddy_models();
    if models.is_empty() {
        return;
    }
    assert!(
        !models.iter().any(|m| m.id == "completion-gf" || m.id == "kling-video-v3"),
        "非对话模型不应出现在下拉列表中"
    );
    let rated_count = models.iter().filter(|m| m.credits.ends_with('x')).count();
    assert!(rated_count >= 5, "应提取出真实消耗速率，实际仅 {rated_count} 项");
}

#[test]
fn dsh_auth_detection_models_endpoint_and_key_clearing() {
    assert!(is_dsh_auth_error(
        "Authentication Fails, Your api key: ****ee25 is invalid (request id: d98fa887-98b0-4484-a64e-ab808f529495)"
    ));
    assert!(is_dsh_auth_error("MISSING_CREDENTIAL"));
    assert!(!is_dsh_auth_error("network timeout"));

    assert_eq!(
        normalize_models_endpoint("https://api.deepseek.com"),
        "https://api.deepseek.com/v1/models"
    );
    assert_eq!(
        normalize_models_endpoint("https://api.deepseek.com/v1/"),
        "https://api.deepseek.com/v1/models"
    );
    assert_eq!(
        normalize_models_endpoint("https://api.deepseek.com/v1/chat/completions"),
        "https://api.deepseek.com/v1/models"
    );

    let mut map = serde_json::Map::new();
    map.insert("api_key".into(), "old-bad-key".into());
    map.insert("api_key_ref".into(), "old-ref".into());
    apply_profile_api_key_fields(&mut map, "", "");
    assert!(!map.contains_key("api_key"));
    assert!(!map.contains_key("api_key_ref"));

    apply_profile_api_key_fields(&mut map, " sk-valid ", "");
    assert_eq!(map.get("api_key").and_then(|v| v.as_str()), Some("sk-valid"));
    assert!(!map.contains_key("api_key_ref"));
}

#[test]
fn context_continuity_helpers_preserve_prior_turns_and_workbuddy_session_id() {
    let mk = |role: &str, content: &str| ChatMsg {
        role: role.into(),
        content: content.into(),
        images: Vec::new(),
        created_at: String::new(),
    };
    let history = vec![
        mk("user", "记住暗号蓝鲸9527"),
        mk("assistant", "收到，已记住蓝鲸9527。"),
        mk("error", "旧错误不应进入上下文"),
        mk("user", "我刚才说的暗号是什么？"),
        mk("assistant", ""),
    ];

    // 仅应包含本轮之前的 user/assistant 历史，排除错误消息、本轮 user 与空 assistant 占位
    let block = build_prior_context_block(&history, 10, 1000).expect("should include prior turns");
    assert!(block.contains("用户：记住暗号蓝鲸9527"));
    assert!(block.contains("助手：收到，已记住蓝鲸9527。"));
    assert!(!block.contains("旧错误不应进入上下文"));
    assert!(!block.contains("我刚才说的暗号是什么？"));

    // 首轮对话没有前文上下文
    let first_turn = vec![mk("user", "你好"), mk("assistant", "")];
    assert!(build_prior_context_block(&first_turn, 10, 1000).is_none());

    // OpenAI 裁剪应保留最新消息并在超限时丢弃最早消息
    let trimmed = trim_openai_history(&history, 2, 1000);
    assert_eq!(trimmed.len(), 2);
    assert_eq!(trimmed[0].content, "收到，已记住蓝鲸9527。");
    assert_eq!(trimmed[1].content, "我刚才说的暗号是什么？");

    // WorkBuddy stream-json session_id 解析
    let ev = serde_json::json!({"type": "system", "session_id": "01a26afa-44db-708b-a63d-d48958769f6b"});
    assert_eq!(
        extract_workbuddy_session_id(&ev).as_deref(),
        Some("01a26afa-44db-708b-a63d-d48958769f6b")
    );
}

#[test]
fn live_tool_progress_and_voice_compaction_work() {
    let bash_input = serde_json::json!({"command": "wsl -d Ubuntu-22.04 -- rm -rf /home/wxy/code/crosspet"});
    let st = describe_tool_status("Bash", Some(&bash_input));
    assert!(st.starts_with("正在执行命令：wsl -d Ubuntu-22.04"));

    let read_input = serde_json::json!({"file_path": "/home/wxy/code/AutoDing/README.md"});
    assert_eq!(
        describe_tool_status("Read", Some(&read_input)),
        "正在查看文件：README.md"
    );

    let wb_thinking = serde_json::json!({
        "type": "stream_event",
        "event": {"type": "content_block_start", "content_block": {"type": "thinking"}}
    });
    assert_eq!(
        workbuddy_status_from_value(&wb_thinking).as_deref(),
        Some("正在思考方案…")
    );

    let wb_tool = serde_json::json!({
        "type": "assistant",
        "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {"command": "ls -la"}}]}
    });
    assert_eq!(
        workbuddy_status_from_value(&wb_tool).as_deref(),
        Some("正在执行命令：ls -la")
    );

    let dsh_tool = r#"{"type":"tool_call","tool":"pwsh","input":{"command":"git pull"}}"#;
    assert_eq!(
        parse_dsh_json_line(dsh_tool),
        DshLineEvent::Status("正在执行命令：git pull".into())
    );
    assert_eq!(
        parse_dsh_json_line(r#"{"type":"tool_result","status":"completed"}"#),
        DshLineEvent::Status("执行完成，正在整理回复…".into())
    );

    let raw = "已经删掉啦！\n```bash\nrm -rf /home/wxy/code/crosspet\n```\n**目录已清空**，可以继续下一步。";
    let compact = compact_tool_result_for_voice(raw);
    assert!(compact.contains("已经删掉啦！"));
    assert!(compact.contains("目录已清空"));
    assert!(!compact.contains("```"));
    assert!(!compact.contains("rm -rf"));
}

#[test]
fn antigravity_stream_json_event_parsing() {
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"init","conversation_id":"cid-123","init":{"model":"gemini-4-hydrogen-low","cwd":"D:\\code"}}"#
        ),
        AntigravityStreamEvent::Init {
            conversation_id: Some("cid-123".into()),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"你好主人"}}"#
        ),
        AntigravityStreamEvent::Delta {
            conversation_id: Some("cid-123".into()),
            text: "你好主人".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"cargo test"}}}}"#
        ),
        AntigravityStreamEvent::Status {
            conversation_id: Some("cid-123".into()),
            text: "正在执行命令：cargo test".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"view_file","tool_info":{"name":"view_file","parameters":{"AbsolutePath":"D:\\code\\pet_chat.rs"}}}}"#
        ),
        AntigravityStreamEvent::Status {
            conversation_id: Some("cid-123".into()),
            text: "正在查看文件：pet_chat.rs".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":3,"state":"DONE","step_type":"tool","tool_name":"view_file"}}"#
        ),
        AntigravityStreamEvent::Status {
            conversation_id: Some("cid-123".into()),
            text: "执行完成，正在整理回复…".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"step_update","step_update":{"conversation_id":"cid-123","step_index":4,"state":"ACTIVE","step_type":"thinking"}}"#
        ),
        AntigravityStreamEvent::Status {
            conversation_id: Some("cid-123".into()),
            text: "正在思考方案…".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"result","result":{"conversation_id":"cid-123","status":"SUCCESS","response":"完成\n","num_turns":1}}"#
        ),
        AntigravityStreamEvent::Result {
            conversation_id: Some("cid-123".into()),
            status: "SUCCESS".into(),
            response: "完成\n".into(),
            error: String::new(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line(
            r#"{"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"authentication required"}}"#
        ),
        AntigravityStreamEvent::Result {
            conversation_id: None,
            status: "ERROR".into(),
            response: String::new(),
            error: "authentication required".into(),
        }
    );
    assert_eq!(
        parse_antigravity_stream_line("warning: some stderr or stdout notice"),
        AntigravityStreamEvent::Ignore {
            conversation_id: None,
        }
    );
}

#[test]
fn antigravity_models_output_parsing_and_display_labels() {
    let raw = "\
Fetching available models...\n\
gemini-4-neon-high\tGemini Neon (High)\n\
gemini-4-hydrogen-low\tGemini Hydrogen (Low)\n\
gemini-4-neon-high\tGemini Neon (High)\n\
claude-sonnet-5-5-high   Claude Sonnet 5.5 (High)\n\
warning: ignored line\n";
    let models = parse_antigravity_models_output(raw);
    assert_eq!(models.len(), 3);
    assert_eq!(models[0].id, "gemini-4-neon-high");
    assert_eq!(models[0].name, "Gemini Neon (High)");
    assert_eq!(models[1].id, "gemini-4-hydrogen-low");
    assert_eq!(models[2].id, "claude-sonnet-5-5-high");
    assert_eq!(models[2].name, "Claude Sonnet 5.5 (High)");

    assert_eq!(antigravity_model_display_label("", &models), "CLI 默认");
    assert_eq!(antigravity_model_display_label("auto", &models), "CLI 默认");
    assert_eq!(
        antigravity_model_display_label("gemini-4-hydrogen-low", &models),
        "Gemini Hydrogen (Low)"
    );
    assert_eq!(
        antigravity_model_display_label("gemini-4-carbon-high", &[]),
        "Gemini Carbon (High)"
    );
    assert_eq!(
        antigravity_model_display_label("custom-experimental-model", &models),
        "custom-experimental-model"
    );
}

#[test]
fn antigravity_cli_resolution_permissions_prompt_and_errors() {
    assert_eq!(
        map_antigravity_permission_args("read-only"),
        vec!["--mode".to_string(), "plan".to_string()]
    );
    assert_eq!(
        map_antigravity_permission_args("workspace-write"),
        vec!["--mode".to_string(), "accept-edits".to_string()]
    );
    assert_eq!(
        map_antigravity_permission_args("danger-full-access"),
        vec!["--dangerously-skip-permissions".to_string()]
    );

    assert!(classify_antigravity_error("authentication required").contains("尚未登录"));
    assert!(classify_antigravity_error("invalid model selection").contains("模型不可用"));
    assert!(classify_antigravity_error("HTTP status code 429").contains("配额受限"));

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let unique = format!(
        "daozai-agy-resolve-test-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let base = std::env::temp_dir().join(unique);
    let bin_dir = base.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let _guard = TempDirGuard(base.clone());

    #[cfg(windows)]
    let exe_name = "agy.exe";
    #[cfg(not(windows))]
    let exe_name = "agy";
    let fake_exe = bin_dir.join(exe_name);
    std::fs::write(&fake_exe, "mock").unwrap();

    assert_eq!(
        resolve_antigravity_cmd_with_candidates("", &[fake_exe.clone()], false).unwrap(),
        fake_exe
    );
    let quoted_root = format!("\"{}\"", base.display());
    assert_eq!(
        resolve_antigravity_cmd_with_candidates(&quoted_root, &[], false).unwrap(),
        fake_exe
    );
    assert!(
        resolve_antigravity_cmd_with_candidates(
            &base.join("missing.exe").to_string_lossy(),
            &[],
            false
        )
        .is_err()
    );

    let history = vec![
        ChatMsg {
            role: "user".into(),
            content: "上一轮消息".into(),
            images: Vec::new(),
            created_at: String::new(),
        },
        ChatMsg {
            role: "assistant".into(),
            content: "上一轮回复".into(),
            images: Vec::new(),
            created_at: String::new(),
        },
        ChatMsg {
            role: "user".into(),
            content: "当前问题".into(),
            images: Vec::new(),
            created_at: String::new(),
        },
        ChatMsg {
            role: "assistant".into(),
            content: String::new(),
            images: Vec::new(),
            created_at: String::new(),
        },
    ];
    let fresh = build_antigravity_prompt_text(
        "你是小蓝鲸女仆",
        true,
        false,
        &history,
        "当前问题",
        &[PathBuf::from("C:\\tmp\\shot.png")],
        true,
    );
    assert!(fresh.contains("【角色与对话要求】"));
    assert!(fresh.contains("你是小蓝鲸女仆"));
    assert!(fresh.contains("用户：上一轮消息"));
    assert!(fresh.contains("C:\\tmp\\shot.png"));
    assert!(fresh.ends_with("当前问题"));

    let resumed = build_antigravity_prompt_text(
        "你是小蓝鲸女仆",
        false,
        false,
        &history,
        "第二轮",
        &[],
        false,
    );
    assert_eq!(resumed, "第二轮");

    let mode_update = build_antigravity_prompt_text(
        "【语音通话模式】简洁口语",
        true,
        true,
        &history,
        "你好",
        &[],
        false,
    );
    assert!(mode_update.contains("【对话模式更新"));
    assert!(mode_update.contains("【语音通话模式】"));
}

#[test]
fn installed_antigravity_cli_auto_detects_and_passes_self_test() {
    let Ok(exe) = resolve_antigravity_cmd("") else {
        return;
    };
    assert!(exe.is_file(), "resolved agy executable should exist: {}", exe.display());
    let mut prof = DshProviderProfile::default();
    prof.backend = "antigravity".into();
    let msg = test_antigravity_blocking(&prof)
        .expect("installed Antigravity CLI self-test should succeed");
    assert!(
        msg.contains("Antigravity"),
        "unexpected Antigravity self-test output: {msg}"
    );
}
