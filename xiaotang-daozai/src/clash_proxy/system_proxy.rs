use super::*;

#[cfg(windows)]
pub(super) fn is_system_proxy_enabled_for_port(port: u16) -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings"),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
        .0 != 0
        {
            return false;
        }
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            key,
            w!("ProxyEnable"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size),
        );
        let enabled = rc.0 == 0 && val != 0;
        let mut port_match = false;
        if enabled {
            let mut buf = [0u16; 256];
            let mut bsize = (buf.len() * 2) as u32;
            let rc2 = RegQueryValueExW(
                key,
                w!("ProxyServer"),
                None,
                None,
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bsize),
            );
            if rc2.0 == 0 {
                let len = (bsize as usize / 2).min(buf.len());
                let s = String::from_utf16_lossy(&buf[..len])
                    .trim_end_matches('\0')
                    .to_string();
                let suffix = format!(":{port}");
                port_match = s.ends_with(&suffix) || s.contains(&format!("{suffix};"));
            }
        }
        let _ = RegCloseKey(key);
        enabled && port_match
    }
}

#[cfg(not(windows))]
pub(super) fn is_system_proxy_enabled_for_port(_port: u16) -> bool {
    false
}

/// 生成 Windows WinINET / Chromium 兼容的系统代理绕过列表：
/// 包含本机回环、RFC 1918 私网、RFC 6598 共享地址空间（Tailscale / CGNAT `100.64.0.0/10`）、`*.ts.net` 以及用户自定义白名单。
pub(super) fn system_proxy_bypass(custom_rules: &[String]) -> String {
    let mut parts: Vec<String> = vec![
        "localhost".into(),
        "127.*".into(),
        "192.168.*".into(),
        "10.*".into(),
    ];
    for b in 16..=31 {
        parts.push(format!("172.{b}.*"));
    }
    for b in 64..=127 {
        parts.push(format!("100.{b}.*"));
    }
    parts.extend([
        "*.ts.net".into(),
        "*.local".into(),
        "*.lan".into(),
    ]);
    for entry in custom_rules {
        for tok in bypass_entry_wininet_tokens(entry) {
            if !parts.iter().any(|p| p.eq_ignore_ascii_case(&tok)) {
                parts.push(tok);
            }
        }
    }
    parts.push("<local>".into());
    parts.join(";")
}

/// 参考 clash-verge-rev (`sysproxy`) 实现：通过 WinINET `INTERNET_OPTION_PER_CONNECTION_OPTION (75)`
/// 原子更新 Windows `DefaultConnectionSettings` 与系统代理注册表，确保 Chrome / Edge 等浏览器即时生效。
#[cfg(windows)]
pub(super) fn set_system_proxy(enable: bool, port: u16, custom_bypass: &[String]) -> Result<(), String> {
    const INTERNET_OPTION_REFRESH: u32 = 37;
    const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
    const INTERNET_OPTION_PER_CONNECTION_OPTION: u32 = 75;
    const INTERNET_PER_CONNECTION_FLAGS: u32 = 1;
    const INTERNET_PER_CONNECTION_PROXY_SERVER: u32 = 2;
    const INTERNET_PER_CONNECTION_PROXY_BYPASS: u32 = 3;
    const PROXY_TYPE_DIRECT: u32 = 1;
    const PROXY_TYPE_PROXY: u32 = 2;

    #[repr(C)]
    union OptionValue {
        dw_value: u32,
        psz_value: *mut u16,
        ft_value: [u32; 2],
    }

    #[repr(C)]
    struct InternetPerConnOptionW {
        dw_option: u32,
        value: OptionValue,
    }

    #[repr(C)]
    struct InternetPerConnOptionListW {
        dw_size: u32,
        psz_connection: *mut u16,
        dw_option_count: u32,
        dw_option_error: u32,
        p_options: *mut InternetPerConnOptionW,
    }

    #[link(name = "wininet")]
    extern "system" {
        fn InternetSetOptionW(
            h: *mut std::ffi::c_void,
            opt: u32,
            buf: *mut std::ffi::c_void,
            len: u32,
        ) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let mut server_w = wide(&format!("127.0.0.1:{port}"));
    let mut bypass_w = wide(&system_proxy_bypass(custom_bypass));

    unsafe {
        if enable {
            let mut opts = [
                InternetPerConnOptionW {
                    dw_option: INTERNET_PER_CONNECTION_FLAGS,
                    value: OptionValue {
                        dw_value: PROXY_TYPE_DIRECT | PROXY_TYPE_PROXY,
                    },
                },
                InternetPerConnOptionW {
                    dw_option: INTERNET_PER_CONNECTION_PROXY_SERVER,
                    value: OptionValue {
                        psz_value: server_w.as_mut_ptr(),
                    },
                },
                InternetPerConnOptionW {
                    dw_option: INTERNET_PER_CONNECTION_PROXY_BYPASS,
                    value: OptionValue {
                        psz_value: bypass_w.as_mut_ptr(),
                    },
                },
            ];
            let mut list = InternetPerConnOptionListW {
                dw_size: std::mem::size_of::<InternetPerConnOptionListW>() as u32,
                psz_connection: std::ptr::null_mut(),
                dw_option_count: opts.len() as u32,
                dw_option_error: 0,
                p_options: opts.as_mut_ptr(),
            };
            let ok = InternetSetOptionW(
                std::ptr::null_mut(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                &mut list as *mut _ as *mut std::ffi::c_void,
                std::mem::size_of::<InternetPerConnOptionListW>() as u32,
            );
            if ok == 0 {
                return Err("WinINET 设置系统代理失败（INTERNET_OPTION_PER_CONNECTION_OPTION）".into());
            }
        } else {
            let mut opts = [InternetPerConnOptionW {
                dw_option: INTERNET_PER_CONNECTION_FLAGS,
                value: OptionValue {
                    dw_value: PROXY_TYPE_DIRECT,
                },
            }];
            let mut list = InternetPerConnOptionListW {
                dw_size: std::mem::size_of::<InternetPerConnOptionListW>() as u32,
                psz_connection: std::ptr::null_mut(),
                dw_option_count: opts.len() as u32,
                dw_option_error: 0,
                p_options: opts.as_mut_ptr(),
            };
            let _ = InternetSetOptionW(
                std::ptr::null_mut(),
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                &mut list as *mut _ as *mut std::ffi::c_void,
                std::mem::size_of::<InternetPerConnOptionListW>() as u32,
            );
        }
        let _ = InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null_mut(), 0);
        let _ = InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_REFRESH, std::ptr::null_mut(), 0);
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn set_system_proxy(_enable: bool, _port: u16, _custom_bypass: &[String]) -> Result<(), String> {
    Ok(())
}
