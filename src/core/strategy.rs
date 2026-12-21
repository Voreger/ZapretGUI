use crate::core::discovery::VersionInfo;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub binary: PathBuf,
    pub args: String,
    pub working_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameFilterMode {
    Disabled,
    All,
    Tcp,
    Udp,
}

impl GameFilterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            GameFilterMode::Disabled => "disabled",
            GameFilterMode::All => "all",
            GameFilterMode::Tcp => "tcp",
            GameFilterMode::Udp => "udp",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "all" => GameFilterMode::All,
            "tcp" => GameFilterMode::Tcp,
            "udp" => GameFilterMode::Udp,
            _ => GameFilterMode::Disabled,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GameFilter {
    pub mode: GameFilterMode,
    pub tcp: String,
    pub udp: String,
}

impl Default for GameFilter {
    fn default() -> Self {
        Self {
            mode: GameFilterMode::Disabled,
            tcp: "1024-65535".into(),
            udp: "1024-65535".into(),
        }
    }
}

impl GameFilter {
    /// Значения переменных %GameFilter%, %GameFilterTCP%, %GameFilterUDP%
    fn values(&self) -> (String, String, String) {
        match self.mode {
            GameFilterMode::Disabled => ("12".into(), "12".into(), "12".into()),
            GameFilterMode::All => (self.tcp.clone(), self.tcp.clone(), self.udp.clone()),
            GameFilterMode::Tcp => (self.tcp.clone(), self.tcp.clone(), "12".into()),
            GameFilterMode::Udp => (self.udp.clone(), "12".into(), self.udp.clone()),
        }
    }
}

fn flag_file(version: &VersionInfo, name: &str) -> PathBuf {
    version.path.join("utils").join(name)
}

pub fn read_game_filter(version: &VersionInfo) -> GameFilter {
    let mut filter = GameFilter::default();
    let path = flag_file(version, "game_filter.enabled");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return filter;
    };

    let mut tcp_candidate = None;
    let mut udp_candidate = None;

    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        let value = value.trim();
        match key.as_str() {
            "mode" => filter.mode = GameFilterMode::from_str(value),
            "all" => filter.mode = GameFilterMode::All,
            "tcp" => {
                if value.is_empty() {
                    filter.mode = GameFilterMode::Tcp;
                } else {
                    tcp_candidate = Some(value.to_string());
                }
            }
            "udp" => {
                if value.is_empty() {
                    filter.mode = GameFilterMode::Udp;
                } else {
                    udp_candidate = Some(value.to_string());
                }
            }
            _ => {}
        }
    }

    if let Some(v) = tcp_candidate {
        if validate_ports(&v) {
            filter.tcp = v;
        }
    }
    if let Some(v) = udp_candidate {
        if validate_ports(&v) {
            filter.udp = v;
        }
    }
    filter
}

pub fn write_game_filter(version: &VersionInfo, filter: &GameFilter) -> std::io::Result<()> {
    let path = flag_file(version, "game_filter.enabled");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = format!(
        "mode={}\r\ntcp={}\r\nudp={}\r\n",
        filter.mode.as_str(),
        filter.tcp,
        filter.udp
    );
    std::fs::write(path, text)
}

/// Читает режим из `utils\youtube_ws.enabled` так же, как `service.bat`:
/// нет файла — `ws-disorder`; файл есть, но валидного `mode=` нет — `disabled`.
pub fn read_youtube_ws(version: &VersionInfo) -> YoutubeWsMode {
    let path = flag_file(version, "youtube_ws.enabled");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return YoutubeWsMode::WsDisorder;
    };

    let mut mode = YoutubeWsMode::Disabled;
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("mode") {
            if let Some(parsed) = YoutubeWsMode::parse(value) {
                mode = parsed;
            }
        }
    }
    mode
}

pub fn write_youtube_ws(version: &VersionInfo, mode: YoutubeWsMode) -> std::io::Result<()> {
    let path = flag_file(version, "youtube_ws.enabled");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("mode={}\r\n", mode.as_str()))
}

/// Проверка диапазонов вида "1024-65535" или "80,443,8000-8100".
pub fn validate_ports(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    value.split(',').all(|item| {
        let item = item.trim();
        if item.is_empty() {
            return false;
        }
        let (start, end) = match item.split_once('-') {
            Some((a, b)) => (a, b),
            None => (item, item),
        };
        let Ok(start_num) = start.parse::<u32>() else {
            return false;
        };
        let Ok(end_num) = end.parse::<u32>() else {
            return false;
        };
        start_num >= 1 && end_num <= 65535 && start_num <= end_num
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YoutubeWsMode {
    Disabled,
    WsDisorder,
    WsDisorder2,
    WsFake,
}

impl YoutubeWsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            YoutubeWsMode::Disabled => "disabled",
            YoutubeWsMode::WsDisorder => "ws-disorder",
            YoutubeWsMode::WsDisorder2 => "ws-disorder2",
            YoutubeWsMode::WsFake => "ws-fake",
        }
    }

    /// Строгий разбор значения из `utils\youtube_ws.enabled`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "disabled" => Some(YoutubeWsMode::Disabled),
            "ws-disorder" => Some(YoutubeWsMode::WsDisorder),
            "ws-disorder2" => Some(YoutubeWsMode::WsDisorder2),
            "ws-fake" => Some(YoutubeWsMode::WsFake),
            _ => None,
        }
    }

    /// Индекс для чипов в интерфейсе: 0 — выкл, 1 — ws-disorder, 2 — ws-disorder2, 3 — ws-fake.
    pub fn from_index(index: i32) -> Self {
        match index {
            0 => YoutubeWsMode::Disabled,
            2 => YoutubeWsMode::WsDisorder2,
            3 => YoutubeWsMode::WsFake,
            _ => YoutubeWsMode::WsDisorder,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            YoutubeWsMode::Disabled => 0,
            YoutubeWsMode::WsDisorder => 1,
            YoutubeWsMode::WsDisorder2 => 2,
            YoutubeWsMode::WsFake => 3,
        }
    }
}

/// Возвращает (%YoutubeWSOptions%, %YoutubeWSProfile%) для версии 2.x.
fn youtube_ws_vars(version: &VersionInfo) -> (String, String) {
    if !version.has_youtube_ws {
        return (String::new(), String::new());
    }

    let (actions, extra) = match read_youtube_ws(version) {
        YoutubeWsMode::Disabled => return (String::new(), String::new()),
        YoutubeWsMode::WsFake => (
            "--lua-desync=fake:blob=gz:tcp_seq=-10000:tcp_ack=-66000:ip_id=zero:repeats=5 --lua-desync=multidisorder:pos=1,midsld:ip_id=zero",
            "--blob=gz:0x00000000",
        ),
        YoutubeWsMode::WsDisorder => (
            "--lua-desync=multidisorder:pos=1,midsld-1:ip_id=zero",
            "",
        ),
        YoutubeWsMode::WsDisorder2 => (
            "--lua-desync=multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero",
            "",
        ),
    };

    let lua = format!("{}\\", version.path.join("lua").display());
    let mut options = format!(
        "--wf-tcp-empty=1 --ipcache-hostname=1 --lua-init=@\"{}wssize-compensate.lua\" --lua-init=@\"{}wssize-retry.lua\"",
        lua, lua
    );
    if !extra.is_empty() {
        options.push(' ');
        options.push_str(extra);
    }

    let profile = format!(
        "--name=GooglevideoWS --filter-tcp=443 --hostlist-domains=googlevideo.com --payload=all --in-range=-s1 --lua-desync=wssize_first_retry --lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 --payload=tls_client_hello {} --new",
        actions
    );

    (options, profile)
}

/// Создаёт пользовательские списки, если их нет (как :load_user_lists).
pub fn ensure_user_lists(version: &VersionInfo) {
    let lists = version.path.join("lists");
    let _ = std::fs::create_dir_all(&lists);

    let files: [(&str, &str); 3] = [
        ("ipset-exclude-user.txt", "203.0.113.113/32\r\n"),
        (
            "list-general-user.txt",
            "# Never leave this file empty\r\ndomain.example.abc\r\n",
        ),
        ("list-exclude-user.txt", "domain.example.abc\r\n"),
    ];

    for (name, content) in files {
        let path = lists.join(name);
        if !path.exists() {
            let _ = std::fs::write(path, content);
        }
    }
}

/// Достаёт команду winws из батника стратегии и подставляет переменные.
pub fn build_launch_spec(version: &VersionInfo, strategy: &str) -> Result<LaunchSpec, String> {
    if !version.binary.is_file() {
        return Err(format!("не найден бинарник {}", version.binary.display()));
    }

    let path = version.path.join(strategy);
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("не удалось прочитать {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);

    let raw_args = extract_winws_args(&text)
        .ok_or_else(|| format!("в {strategy} не найдена команда winws"))?;

    ensure_user_lists(version);
    let raw_args = substitute_vars(version, &raw_args);

    Ok(LaunchSpec {
        binary: version.binary.clone(),
        args: raw_args,
        working_dir: version.path.join("bin"),
    })
}

/// Повторяет обработку ^ в cmd.exe: вне кавычек символ экранирования
/// убирается, следующий символ остаётся как есть (например, ^! -> !).
fn unescape_caret(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_quotes = false;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                out.push(ch);
            }
            '^' if !in_quotes => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

fn extract_winws_args(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut collected = String::new();
    let mut capturing = false;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if !capturing {
            let lower = trimmed.to_lowercase();
            if !lower.starts_with("start ") || !lower.contains("winws") {
                continue;
            }
            let Some(pos) = lower.find("winws") else {
                continue;
            };
            let Some(exe_end) = lower[pos..].find(".exe") else {
                continue;
            };
            let args_start = pos + exe_end + 4;
            let rest = trimmed.get(args_start..).unwrap_or("").trim_start();
            // После "winws.exe" в батнике может стоять закрывающая кавычка.
            let rest = rest.strip_prefix('"').unwrap_or(rest).trim_start();
            let rest = rest.trim_end().trim_end_matches('^').trim();
            if !rest.is_empty() {
                collected.push_str(&unescape_caret(rest));
            }
            capturing = true;
            continue;
        }

        // В стратегиях после команды winws идут только её аргументы.
        // Пустые строки (в 2.0.0 они есть) пропускаем, а всё постороннее
        // считаем концом команды.
        if trimmed == "^" {
            continue;
        }
        if !(trimmed.starts_with("--") || trimmed.starts_with('%')) {
            break;
        }
        let piece = trimmed.trim_end_matches('^').trim();
        if !piece.is_empty() {
            if !collected.is_empty() {
                collected.push(' ');
            }
            collected.push_str(&unescape_caret(piece));
        }
    }

    if collected.trim().is_empty() {
        None
    } else {
        Some(collected.trim().to_string())
    }
}

fn substitute_vars(version: &VersionInfo, args: &str) -> String {
    let filter = read_game_filter(version);
    let (game, tcp, udp) = filter.values();
    let (ws_options, ws_profile) = youtube_ws_vars(version);

    let bin = format!("{}\\", version.path.join("bin").display());
    let lists = format!("{}\\", version.path.join("lists").display());
    let lua = format!("{}\\", version.path.join("lua").display());

    args.replace("%BIN%", &bin)
        .replace("%LISTS%", &lists)
        .replace("%LUA%", &lua)
        .replace("%GameFilterTCP%", &tcp)
        .replace("%GameFilterUDP%", &udp)
        .replace("%GameFilter%", &game)
        .replace("%YoutubeWSOptions%", &ws_options)
        .replace("%YoutubeWSProfile%", &ws_profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_validation() {
        assert!(validate_ports("1024-65535"));
        assert!(validate_ports("80,443,8000-8100"));
        assert!(!validate_ports(""));
        assert!(!validate_ports("0-10"));
        assert!(!validate_ports("70000"));
        assert!(!validate_ports("200-100"));
    }

    #[test]
    fn extracts_multiline_args() {
        let text = "@echo off\r\nstart \"zapret: x\" /min \"%BIN%winws.exe\" --wf-tcp=80 ^\r\n--new ^\r\n--name=x\r\n";
        let args = extract_winws_args(text).unwrap();
        assert_eq!(args, "--wf-tcp=80 --new --name=x");
    }

    #[test]
    fn skips_blank_lines_between_continuations() {
        let text = "start \"zapret: x\" /min \"%BIN%winws2.exe\" --wf-tcp-out=80 ^\n\n--lua-init=@\"%LUA%a.lua\" ^\n\n--new ^\n--name=x\n";
        let args = extract_winws_args(text).unwrap();
        assert_eq!(
            args,
            "--wf-tcp-out=80 --lua-init=@\"%LUA%a.lua\" --new --name=x"
        );
    }

    #[test]
    fn unescapes_cmd_caret() {
        let text =
            "start \"zapret: x\" /min \"%BIN%winws.exe\" --dpi-desync-fake-tls=^! ^\r\n--new\r\n";
        let args = extract_winws_args(text).unwrap();
        assert_eq!(args, "--dpi-desync-fake-tls=! --new");
    }

    #[test]
    fn parses_real_strategy_files() {
        let cases = [
            (
                r"C:\Zapret\zapret-discord-youtube-1.10.3\general.bat",
                "--wf-tcp=",
                "--dpi-desync-fake-unknown-udp=\"%BIN%ACTIVE_GAME_UDP.bin\" --dpi-desync-cutoff=n2",
            ),
            (
                r"C:\Zapret\zapret-discord-youtube-2.0.0\general.bat",
                "--wf-tcp-out=",
                "--lua-desync=fake:blob=ACTIVE_GAME:repeats=12:payload=all",
            ),
        ];

        for (path, first, last) in cases {
            let path = std::path::Path::new(path);
            if !path.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(path).unwrap();
            let args = extract_winws_args(&text).unwrap();
            assert!(
                args.starts_with(first),
                "{path:?}: {}",
                &args[..80.min(args.len())]
            );
            assert!(
                args.ends_with(last),
                "{path:?}: ...{}",
                &args[args.len().saturating_sub(80)..]
            );
            assert!(!args.contains("^"));
        }
    }

    fn temp_version(tag: &str) -> VersionInfo {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);

        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "zapretgui-test-{}-{}-{}",
            std::process::id(),
            tag,
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("utils")).unwrap();
        std::fs::write(dir.join("bin").join("winws2.exe"), b"").unwrap();

        VersionInfo {
            name: "test".into(),
            path: dir.clone(),
            binary: dir.join("bin").join("winws2.exe"),
            has_youtube_ws: false,
        }
    }

    #[test]
    fn game_filter_roundtrip() {
        let version = temp_version("game-filter");

        let filter = read_game_filter(&version);
        assert_eq!(filter.mode, GameFilterMode::Disabled);

        let filter = GameFilter {
            mode: GameFilterMode::All,
            tcp: "1024-65535".into(),
            udp: "20000-30000".into(),
        };
        write_game_filter(&version, &filter).unwrap();

        let back = read_game_filter(&version);
        assert_eq!(back.mode, GameFilterMode::All);
        assert_eq!(back.tcp, "1024-65535");
        assert_eq!(back.udp, "20000-30000");

        // Некорректные диапазоны не должны попадать в аргументы запуска.
        std::fs::write(
            version.path.join("utils").join("game_filter.enabled"),
            "mode=all\r\ntcp=bad\r\nudp=1-2\r\n",
        )
        .unwrap();
        let back = read_game_filter(&version);
        assert_eq!(back.tcp, "1024-65535");
        assert_eq!(back.udp, "1-2");

        let _ = std::fs::remove_dir_all(&version.path);
    }

    fn temp_youtube_version(tag: &str) -> VersionInfo {
        let mut version = temp_version(tag);
        version.has_youtube_ws = true;
        std::fs::create_dir_all(version.path.join("lua")).unwrap();
        std::fs::write(version.path.join("lua").join("wssize-retry.lua"), b"").unwrap();
        version
    }

    #[test]
    fn youtube_ws_roundtrip_and_defaults() {
        let version = temp_youtube_version("youtube-ws");

        // Без файла zapret включает ws-disorder по умолчанию.
        assert_eq!(read_youtube_ws(&version), YoutubeWsMode::WsDisorder);

        for mode in [
            YoutubeWsMode::Disabled,
            YoutubeWsMode::WsDisorder,
            YoutubeWsMode::WsDisorder2,
            YoutubeWsMode::WsFake,
        ] {
            write_youtube_ws(&version, mode).unwrap();
            assert_eq!(read_youtube_ws(&version), mode);
        }

        // Файл с неизвестным режимом трактуется как disabled, как в service.bat.
        std::fs::write(
            version.path.join("utils").join("youtube_ws.enabled"),
            "mode=unknown\r\n",
        )
        .unwrap();
        assert_eq!(read_youtube_ws(&version), YoutubeWsMode::Disabled);

        for (index, mode) in [
            (0, YoutubeWsMode::Disabled),
            (1, YoutubeWsMode::WsDisorder),
            (2, YoutubeWsMode::WsDisorder2),
            (3, YoutubeWsMode::WsFake),
        ] {
            assert_eq!(mode.index(), index);
            assert_eq!(YoutubeWsMode::from_index(index), mode);
        }

        let _ = std::fs::remove_dir_all(&version.path);
    }

    #[test]
    fn youtube_ws_substitution_in_launch_spec() {
        let version = temp_youtube_version("youtube-ws-spec");
        let bat = "@echo off\r\nstart \"zapret: x\" /min \"%BIN%winws2.exe\" %YoutubeWSOptions% ^\r\n%YoutubeWSProfile% ^\r\n--new ^\r\n--name=test\r\n";
        std::fs::write(version.path.join("general.bat"), bat).unwrap();

        write_youtube_ws(&version, YoutubeWsMode::Disabled).unwrap();
        let spec = build_launch_spec(&version, "general.bat").unwrap();
        assert!(!spec.args.contains('%'));
        assert!(!spec.args.contains("GooglevideoWS"));
        assert!(!spec.args.contains("wssize-retry.lua"));

        write_youtube_ws(&version, YoutubeWsMode::WsDisorder).unwrap();
        let spec = build_launch_spec(&version, "general.bat").unwrap();
        assert!(!spec.args.contains('%'));
        assert!(spec.args.contains("--name=GooglevideoWS"));
        assert!(spec.args.contains("wssize-compensate.lua"));
        assert!(spec
            .args
            .contains("multidisorder:pos=1,midsld-1:ip_id=zero"));
        assert!(!spec.args.contains("--blob=gz:0x00000000"));

        write_youtube_ws(&version, YoutubeWsMode::WsDisorder2).unwrap();
        let spec = build_launch_spec(&version, "general.bat").unwrap();
        assert!(spec
            .args
            .contains("multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero"));

        write_youtube_ws(&version, YoutubeWsMode::WsFake).unwrap();
        let spec = build_launch_spec(&version, "general.bat").unwrap();
        assert!(spec
            .args
            .contains("--wf-tcp-empty=1 --ipcache-hostname=1 --lua-init=@\""));
        assert!(spec
            .args
            .contains("wssize-retry.lua\" --blob=gz:0x00000000"));
        assert!(spec.args.contains("fake:blob=gz:tcp_seq=-10000"));

        let _ = std::fs::remove_dir_all(&version.path);
    }

    #[test]
    fn youtube_ws_v1_has_no_profile() {
        let version = temp_version("youtube-ws-v1");
        let bat = "@echo off\r\nstart \"zapret: x\" /min \"%BIN%winws.exe\" %YoutubeWSOptions% ^\r\n%YoutubeWSProfile% ^\r\n--new\r\n--name=test\r\n";
        std::fs::write(version.path.join("general.bat"), bat).unwrap();

        let spec = build_launch_spec(&version, "general.bat").unwrap();
        assert!(!spec.args.contains('%'));
        assert!(!spec.args.contains("GooglevideoWS"));

        let _ = std::fs::remove_dir_all(&version.path);
    }

    #[test]
    fn builds_all_real_strategy_specs() {
        let root = std::path::Path::new(r"C:\Zapret");
        if !root.is_dir() {
            return;
        }

        let versions = crate::core::discovery::find_versions(root);
        assert!(!versions.is_empty(), "в C:\\Zapret не найдены версии");

        for version in &versions {
            let strategies = crate::core::discovery::find_strategies(version);
            assert!(!strategies.is_empty(), "{}: нет стратегий", version.name);

            for strategy in &strategies {
                let spec = build_launch_spec(version, strategy)
                    .unwrap_or_else(|e| panic!("{} / {}: {e}", version.name, strategy));
                assert!(
                    spec.args.starts_with("--"),
                    "{} / {}: {:?}",
                    version.name,
                    strategy,
                    spec.args
                );
                assert!(
                    !spec.args.contains('%'),
                    "{} / {}: остались переменные: {:?}",
                    version.name,
                    strategy,
                    spec.args
                );
                assert!(
                    !spec.args.contains('^'),
                    "{} / {}: остался перенос строки: {:?}",
                    version.name,
                    strategy,
                    spec.args
                );
                assert!(spec.working_dir.is_dir());
                assert!(spec.binary.is_file());
            }
        }
    }
}
