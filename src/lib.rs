mod channel;
#[cfg(test)]
mod design_checks;
mod history;
#[cfg(any(test, target_os = "android"))]
mod jni_bridge;
use slint::{Image, ModelRc, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

slint::include_modules!();

// A release owner may opt in to a public, credential-free HTTPS data feed.
const STATUS_URL: Option<&str> = option_env!("ORBIT_STATUS_URL");
const UNKNOWN: i32 = 4;
const VERSION_CODE: i64 = include!(concat!(env!("OUT_DIR"), "/orbit_version_code.rs"));
const VERSION_NAME: &str = env!("CARGO_PKG_VERSION");
// The data-only status feed is independent of permission to fetch executable updates.
// Never infer release trust from it or from an example manifest in this repository.
const UPDATE_MANIFEST_URL: Option<&str> = option_env!("ORBIT_MANIFEST_URL");
const UPDATE_APK_URL: Option<&str> = option_env!("ORBIT_APK_URL");

// ---------------------------------------------------------------- data
#[derive(Clone)]
struct Entry {
    id: &'static str,
    name: &'static str,
    model: String,
    status: String,
    detail: String,
    limit: String,
    host: Option<&'static str>,
    state: i32, // 0 ok, 1 warn, 2 bad, 3 off, 4 unknown
    ping: String,
    ping_state: i32, // 0 unknown, 1 ok, 2 fail
    ping_ms: Option<u128>,
}

fn initial_entries() -> Vec<Entry> {
    // A public directory, not a record of anyone's accounts, models or incidents.
    [
        ("workspace", "Мой сервис", None),
        ("glm", "GLM · Zhipu", Some("open.bigmodel.cn")),
        ("groq", "Groq", Some("api.groq.com")),
        ("cloudflare", "Cloudflare Workers AI", Some("api.cloudflare.com")),
        ("sambanova", "SambaNova", Some("api.sambanova.ai")),
        ("gigachat", "GigaChat", Some("api.giga.chat")),
        ("openrouter", "OpenRouter", Some("openrouter.ai")),
        ("cohere", "Cohere", Some("api.cohere.com")),
        ("nvidia", "NVIDIA", Some("integrate.api.nvidia.com")),
        ("deepseek", "DeepSeek", None),
        ("custom", "Другой сервис", None),
    ].into_iter().map(|(id, name, host)| Entry {
        id, name, host,
        model: if host.is_some() { "Публичный хост" } else { "Карточка каталога" }.into(),
        status: "Нет снимка".into(),
        detail: "Статус сервиса не подтверждён источником.".into(),
        limit: "Нет данных о лимите.".into(),
        state: UNKNOWN,
        ping: host.map_or_else(|| "TCP не настроен".into(), |h| format!("TCP: ещё не проверяли · {h}")),
        ping_state: 0,
        ping_ms: None,
    }).collect()
}

fn summary_line(entries: &[Entry]) -> String {
    let count = |s: i32| entries.iter().filter(|e| e.state == s).count();
    format!(
        "работают {} · нюансы {} · недоступны {} · выключены {} · нет данных {}",
        count(0),
        count(1),
        count(2),
        count(3),
        count(UNKNOWN)
    )
}

// ---------------------------------------------------------------- history
#[cfg(target_os = "android")]
static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn data_dir() -> io::Result<PathBuf> {
    #[cfg(target_os = "android")]
    return DATA_DIR
        .get()
        .cloned()
        .ok_or_else(|| io::Error::other("нет доступа к каталогу приложения"));
    #[cfg(not(target_os = "android"))]
    Ok(std::env::var_os("SHTAB_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".shtab")))
}
/// Fixed UTC+9 for backwards-compatible journal timestamps.
fn journal_time_utc9() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + 9 * 3600;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{:02}.{:02}.{} {:02}:{:02}",
        d,
        m,
        y,
        tod / 3600,
        (tod % 3600) / 60
    )
}

// ---------------------------------------------------------------- checks
enum Msg {
    Ping {
        idx: usize,
        text: String,
        ok: bool,
        ms: Option<u128>,
    },
    Status {
        id: String,
        status: String,
        detail: String,
        state: i32,
        limit: Option<String>,
    },
    Updated(String),
    Done,
    UpdateStatus(String),
    Offer(channel::Release),
    DownloadFailed(channel::Release, String),
    UpdateReady(channel::Release, String),
}

fn ping_once(host: &str) -> (String, bool, Option<u128>) {
    let started = Instant::now();
    let addrs: Vec<_> = match (host, 443).to_socket_addrs() {
        Ok(it) => it.collect(),
        Err(e) => {
            return (
                format!("✗ DNS не ответил ({}) · {host}", e.kind()),
                false,
                None,
            )
        }
    };
    if addrs.is_empty() {
        return (format!("✗ DNS не дал адресов · {host}"), false, None);
    }
    let mut last_err = String::new();
    for addr in addrs {
        let remaining = Duration::from_secs(4).saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&addr, remaining.min(Duration::from_secs(2))) {
            Ok(_) => {
                let ms = started.elapsed().as_millis();
                return (format!("✓ отвечает · {ms} мс · {host}:443"), true, Some(ms));
            }
            Err(e) => {
                last_err = match e.kind() {
                    io::ErrorKind::TimedOut => {
                        "таймаут — от хоста не поступил ответ вовремя".into()
                    }
                    io::ErrorKind::ConnectionRefused => {
                        "соединение отклонено — хост или фильтр на пути отказал".into()
                    }
                    io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable => {
                        "сеть недоступна — нет маршрута до хоста".into()
                    }
                    k => format!("нет соединения ({k})"),
                };
            }
        }
    }
    (format!("✗ {last_err} · {host}:443"), false, None)
}

/// HTTPS поверх TCP: любой HTTP-ответ (хоть 404/401 без ключа) значит,
/// что API-край жив, а не просто открыт порт. Молчание HTTPS не отменяет
/// TCP-результат, а честно помечается.
fn https_probe(host: &str) -> Option<u16> {
    let url = format!("https://{host}/");
    match ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(4))
        .build()
        .get(&url)
        .call()
    {
        Ok(resp) => Some(resp.status()),
        Err(ureq::Error::Status(code, _)) => Some(code),
        Err(_) => None,
    }
}
fn decorate_https(
    host: &str,
    result: (String, bool, Option<u128>),
    probe: fn(&str) -> Option<u16>,
) -> (String, bool, Option<u128>) {
    if !result.1 {
        return result;
    }
    let ms = result.2.unwrap_or(0);
    match probe(host) {
        Some(code) => (
            format!("✓ HTTPS отвечает (код {code}) · {ms} мс · {host}"),
            true,
            result.2,
        ),
        None => (
            format!("✓ TCP отвечает, HTTPS не подтвердился · {ms} мс · {host}"),
            true,
            result.2,
        ),
    }
}
fn ping_host(host: &str) -> (String, bool, Option<u128>) {
    let first = ping_once(host);
    if first.1 {
        return decorate_https(host, first, https_probe);
    }
    // Один повтор против ложных падений на рваной связи.
    std::thread::sleep(Duration::from_secs(2));
    let second = ping_once(host);
    if second.1 {
        let decorated = decorate_https(host, second, https_probe);
        (format!("{} (со второй попытки)", decorated.0), true, decorated.2)
    } else {
        (format!("{} · повтор тоже не ответил", second.0), false, None)
    }
}

/// One in-flight resolver per known host, including across slow/timed-out requests.
/// Late workers write only to their own generation's private receiver.
type Hosts = Vec<(usize, &'static str)>;
type Probe = fn(&str) -> (String, bool, Option<u128>);
fn check_hosts(hosts: Hosts, tx: &Sender<Msg>) {
    check_hosts_with(hosts, tx, Duration::from_secs(16), ping_host)
}
fn check_hosts_with(hosts: Hosts, tx: &Sender<Msg>, max_wait: Duration, probe: Probe) {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::{LazyLock, Mutex};
    static ACTIVE: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Default::default);
    let deadline = Instant::now() + max_wait;
    let (rtx, rrx) = channel();
    let mut pending = BTreeMap::new();
    for (idx, host) in hosts {
        if !ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(host)
        {
            let _ = tx.send(Msg::Ping {
                idx,
                text: format!("TCP: предыдущий запрос DNS ещё не завершён · {host}"),
                ok: false,
                ms: None,
            });
            continue;
        }
        pending.insert(idx, host);
        let out = rtx.clone();
        let launch = std::thread::Builder::new()
            .name("orbit-host".into())
            .spawn(move || {
                let result = probe(host);
                ACTIVE
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(host);
                let _ = out.send((idx, result));
            });
        if launch.is_err() {
            ACTIVE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(host);
        }
    }
    drop(rtx);
    while !pending.is_empty() {
        let Ok((idx, (text, ok, ms))) =
            rrx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        else {
            break;
        };
        pending.remove(&idx);
        let _ = tx.send(Msg::Ping { idx, text, ok, ms });
    }
    for (idx, host) in pending {
        let _ = tx.send(Msg::Ping {
            idx,
            text: format!("TCP: время ожидания истекло · {host}"),
            ok: false,
            ms: None,
        });
    }
}
/// Validate the complete owner-configured snapshot; never accept a partial replacement.
fn parse_feed(bytes: &[u8]) -> Option<serde_json::Value> {
    if bytes.len() > channel::MAX_JSON as usize {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let items = value["items"].as_array()?;
    let mut ids = initial_entries()
        .into_iter()
        .map(|e| e.id)
        .collect::<std::collections::HashSet<_>>();
    for i in items {
        if !ids.remove(i["id"].as_str()?)
            || !i["status"]
                .as_str()
                .is_some_and(|t| !t.is_empty() && t.chars().count() <= 64)
            || !i["state"].as_i64().is_some_and(|n| (0..=i64::from(UNKNOWN)).contains(&n))
            || !i["detail"]
                .as_str()
                .is_some_and(|t| t.chars().count() <= 512)
            || !(i["limit"].is_null()
                || i["limit"]
                    .as_str()
                    .is_some_and(|t| !t.is_empty() && t.chars().count() <= 192))
        {
            return None;
        }
    }
    (ids.is_empty()
        && value["updated"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.chars().count() <= 64))
    .then_some(value)
}
fn fetch_statuses(tx: &Sender<Msg>) {
    let Some(raw) = STATUS_URL.filter(|s| !s.is_empty()) else {
        return;
    };
    let read = || -> Option<serde_json::Value> {
        let url = channel::endpoint(raw).ok()?;
        let resp = channel::get(&url, 8).ok()?;
        let mut bytes = Vec::new();
        channel::copy_bounded(resp.into_reader(), &mut bytes, channel::MAX_JSON).ok()?;
        parse_feed(&bytes)
    };
    let Some(value) = read() else {
        let _=tx.send(Msg::Updated("Новый снимок не загружен. Карточки сохраняют последние показанные данные. TCP проверяется отдельно.".into()));
        return;
    };
    if let Some(updated) = value["updated"].as_str() {
        let _ = tx.send(Msg::Updated(format!(
            "Снимок источника: {updated}. Доступность хоста проверяется отдельно."
        )));
    }
    if let Some(items) = value["items"].as_array() {
        for item in items {
            if let (Some(id), Some(status)) = (item["id"].as_str(), item["status"].as_str()) {
                let _ = tx.send(Msg::Status {
                    id: id.into(),
                    status: status.into(),
                    detail: item["detail"].as_str().unwrap_or_default().into(),
                    state: item["state"].as_i64().unwrap_or(1) as i32,
                    limit: item["limit"].as_str().map(str::to_owned),
                });
            }
        }
    }
}

fn configured_channel() -> Option<(url::Url, url::Url)> {
    channel::owner_endpoints(UPDATE_MANIFEST_URL, UPDATE_APK_URL)
}

fn check_update() -> Result<Msg, String> {
    let (manifest, pin) = configured_channel().ok_or("канал обновлений не настроен")?;
    let response = channel::get(&manifest, 12)?;
    let mut bytes = Vec::new();
    channel::copy_bounded(response.into_reader(), &mut bytes, channel::MAX_JSON)
        .map_err(|e| e.to_string())?;
    match channel::release(&bytes, VERSION_CODE, &pin)? {
        Some(release) => Ok(Msg::Offer(release)),
        None => Ok(Msg::UpdateStatus(format!(
            "новых версий нет · {VERSION_NAME}"
        ))),
    }
}

fn download_update(release: channel::Release) -> Result<Msg, String> {
    let result = (|| -> Result<PathBuf, Box<dyn std::error::Error>> {
        let (_, expected) = configured_channel().ok_or("канал обновлений не настроен")?;
        if expected != release.url {
            return Err("APK не из настроенного канала".into());
        }
        let dir = data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("orbit-update.part");
        let dest = dir.join("shtab-update.apk");
        let body = channel::get(&release.url, 180)?;
        if body
            .header("Content-Length")
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|n| n > channel::MAX_APK)
        {
            return Err("слишком большой APK".into());
        }
        let write = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut reader = body.into_reader();
            let mut head = [0; 4];
            reader.read_exact(&mut head)?;
            if &head != b"PK\x03\x04" {
                return Err("неверный формат APK".into());
            }
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&head)?;
            channel::copy_bounded(reader, &mut file, channel::MAX_APK - 4)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if write.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        write?;
        Ok(dest)
    })();
    result
        .map(|path| Msg::UpdateReady(release, path.to_string_lossy().into_owned()))
        .map_err(|e| e.to_string())
}

/// Скачанный APK ещё на месте: повторное нажатие ставит его сразу, без
/// повторной проверки и скачивания (например, после выдачи разрешения
/// на установку в настройках Android). Если установщик уже забрал файл,
/// его нет — тогда идём обычным путём проверки/скачивания.
fn ready_to_install(path: Option<&str>) -> bool {
    path.is_some_and(|p| std::path::Path::new(p).is_file())
}

const INSTALL_HINT: &str =
    "передано установщику Android · если открылось разрешение — разреши установку и нажми ещё раз";

// ---------------------------------------------------------------- settings
#[derive(Clone, Copy, Default)]
struct Settings {
    light: bool,
    only_working: bool,
    autocheck: bool,
    monitor: bool,
}
impl Settings {
    fn load(dir: &std::path::Path) -> Settings {
        let mut out = Settings::default();
        if let Ok(text) = std::fs::read_to_string(dir.join("settings.txt")) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    let on = v.trim() == "1";
                    match k.trim() {
                        "light" => out.light = on,
                        "only_working" => out.only_working = on,
                        "autocheck" => out.autocheck = on,
                        "monitor" => out.monitor = on,
                        _ => {}
                    }
                }
            }
        }
        out
    }
    fn save(&self, dir: &std::path::Path) {
        let _ = std::fs::create_dir_all(dir);
        let text = format!(
            "light={}\nonly_working={}\nautocheck={}\nmonitor={}\n",
            self.light as u8, self.only_working as u8,
            self.autocheck as u8, self.monitor as u8
        );
        let tmp = dir.join("settings.txt.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("settings.txt"));
        }
    }
}

// ---------------------------------------------------------------- analytics
/// Разбор деталей одной записи истории:
/// "GLM · Zhipu 84 мс, Groq ✗ (таймаут)". Старые записи без причины
/// ("Groq ✗") читаются так же, причина остаётся пустой.
fn history_details(summary: &str) -> Vec<(String, Option<u128>, String)> {
    let Some((_, rest)) = summary.split_once("среднее время TCP ") else {
        return Vec::new();
    };
    let Some((_, details)) = rest.split_once(" · ") else {
        return Vec::new();
    };
    details
        .split(", ")
        .filter_map(|part| {
            if let Some((name, cause)) = part.split_once(" ✗ (") {
                let cause = cause.strip_suffix(')')?;
                Some((name.to_owned(), None, cause.to_owned()))
            } else if let Some(name) = part.strip_suffix(" ✗") {
                Some((name.to_owned(), None, String::new()))
            } else if let Some(name) = part.strip_suffix(" ✓") {
                Some((name.to_owned(), Some(0), String::new()))
            } else if let Some(body) = part.strip_suffix(" мс") {
                let (name, ms) = body.rsplit_once(' ')?;
                Some((name.to_owned(), Some(ms.parse().ok()?), String::new()))
            } else {
                None
            }
        })
        .collect()
}
/// Короткая причина отказа для записи в историю и журнал инцидентов.
fn short_cause(ping: &str) -> &'static str {
    if ping.contains("DNS") {
        "DNS не ответил"
    } else if ping.contains("сеть недоступна") {
        "сеть недоступна"
    } else if ping.contains("отклонено") {
        "соединение отклонено"
    } else if ping.contains("время ожидания истекло") {
        "время ожидания истекло"
    } else if ping.contains("предыдущий запрос") {
        "предыдущий DNS ещё не завершён"
    } else if ping.contains("таймаут") {
        "таймаут"
    } else {
        "нет соединения"
    }
}
fn stats_for(name: &str, history: &[(String, String)]) -> String {
    let mut total = 0u32;
    let mut up = 0u32;
    let mut ms_sum = 0u128;
    let mut ms_n = 0u128;
    for (_, summary) in history {
        for (n, ms, _) in history_details(summary) {
            if n == name {
                total += 1;
                if let Some(ms) = ms {
                    up += 1;
                    if ms > 0 {
                        ms_sum += ms;
                        ms_n += 1;
                    }
                }
            }
        }
    }
    if total == 0 {
        return String::new();
    }
    if ms_n > 0 {
        format!(
            "в истории: отвечал {up}/{total} · средний пинг {} мс",
            ms_sum / ms_n
        )
    } else {
        format!("в истории: отвечал {up}/{total}")
    }
}
fn history_stats_line(entries: &[Entry], history: &[(String, String)]) -> String {
    if history.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = entries
        .iter()
        .filter(|e| e.host.is_some())
        .filter_map(|e| {
            let mut total = 0u32;
            let mut up = 0u32;
            for (_, summary) in history {
                for (n, ms, _) in history_details(summary) {
                    if n == e.name {
                        total += 1;
                        if ms.is_some() {
                            up += 1;
                        }
                    }
                }
            }
            (total > 0).then(|| format!("{} {up}/{total}", e.name.split(" ·").next().unwrap_or(e.name)))
        })
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    format!(
        "Аптайм по истории ({} проверок): {}",
        history.len(),
        parts.join(" · ")
    )
}
/// График пинга одного сервиса по истории: линия в координатах 100x36,
/// сбои — разрывы линии. Возвращает команды Path и честную подпись:
/// без замеров график не выдумывается.
fn chart_for(name: &str, history: &[(String, String)]) -> (String, String) {
    let mut series: Vec<Option<u128>> = history
        .iter()
        .rev()
        .filter_map(|(_, summary)| {
            history_details(summary)
                .into_iter()
                .find(|(n, _, _)| n == name)
                .map(|(_, ms, _)| ms.filter(|v| *v > 0))
        })
        .collect();
    if series.len() > 24 {
        series.drain(..series.len() - 24);
    }
    let values: Vec<u128> = series.iter().filter_map(|v| *v).collect();
    let fails = series.len() - values.len();
    if series.is_empty() {
        return (
            String::new(),
            "график пинга появится после проверок с этого телефона".into(),
        );
    }
    if values.len() < 2 {
        let label = match values.first() {
            Some(ms) => format!(
                "график пинга: пока один замер {ms} мс из {} проверок, линия появится после второго",
                series.len()
            ),
            None => format!(
                "график пинга: успешных замеров нет ({} проверок, все без ответа)",
                series.len()
            ),
        };
        return (String::new(), label);
    }
    let min = *values.iter().min().unwrap();
    let max = *values.iter().max().unwrap();
    let n = series.len();
    let mut commands = String::new();
    let mut in_run = false;
    for (i, value) in series.iter().enumerate() {
        let Some(ms) = value else {
            in_run = false;
            continue;
        };
        let x = if n > 1 {
            2.0 + i as f64 * 96.0 / (n - 1) as f64
        } else {
            50.0
        };
        let y = if max > min {
            32.0 - (*ms - min) as f64 * 28.0 / (max - min) as f64
        } else {
            18.0
        };
        commands.push_str(&format!("{} {x:.1} {y:.1} ", if in_run { "L" } else { "M" }));
        // Одиночная точка между сбоями: короткий отрезок, иначе её не видно.
        let next_ok = series.get(i + 1).is_some_and(|v| v.is_some());
        if !in_run && !next_ok {
            commands.push_str(&format!("L {:.1} {y:.1} ", x + 0.8));
        }
        in_run = true;
    }
    let label = format!(
        "пинг, последние {n} проверок: мин {min} · макс {max} мс · последний {} мс{}",
        values.last().unwrap(),
        if fails > 0 {
            format!(" · без ответа: {fails} (разрывы линии)")
        } else {
            String::new()
        }
    );
    (commands, label)
}
/// "23.12.2026 08:19" (UTC+9) -> минуты, для длительностей инцидентов.
fn parse_when(when: &str) -> Option<i64> {
    let (date, time) = when.split_once(' ')?;
    let mut d = date.split('.');
    let (day, month, year) = (
        d.next()?.parse::<i64>().ok()?,
        d.next()?.parse::<i64>().ok()?,
        d.next()?.parse::<i64>().ok()?,
    );
    let (hh, mm) = time.split_once(':')?;
    // days-from-civil (Howard Hinnant)
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 1440 + hh.parse::<i64>().ok()? * 60 + mm.parse::<i64>().ok()?)
}
fn duration_phrase(mins: i64) -> String {
    if mins < 60 {
        format!("{mins} мин")
    } else if mins < 1440 {
        format!("{} ч {:02} мин", mins / 60, mins % 60)
    } else {
        format!("{} дн {} ч", mins / 1440, (mins % 1440) / 60)
    }
}
struct Incident {
    title: String,
    detail: String,
    ongoing: bool,
    start_min: i64,
    duration_min: Option<i64>,
    cause: String,
}
/// Журнал инцидентов из истории проверок и лога фоновой проверки.
/// Проверка, где не ответил ни один хост, — инцидент сети телефона,
/// а не восемь падений провайдеров: в переходы сервисов она не входит.
/// Длительность честная по проверкам: точный момент падения между
/// проверками неизвестен.
fn incidents(
    entries: &[Entry],
    history: &[(String, String)],
    monitor_log: &str,
) -> Vec<Incident> {
    let checks: Vec<(&String, &String)> =
        history.iter().rev().map(|(w, s)| (w, s)).collect();
    let all_down = |summary: &str| {
        measurements(summary).is_some_and(|(hits, total, _)| hits == 0 && total >= 4)
    };
    let mut out: Vec<Incident> = Vec::new();
    // Инциденты сети: подряд идущие проверки без единого ответа.
    let mut net_start: Option<(&String, usize)> = None;
    for (i, (when, summary)) in checks.iter().enumerate() {
        if all_down(summary) {
            if net_start.is_none() {
                net_start = Some((when, 1));
            } else if let Some((_, count)) = net_start.as_mut() {
                *count += 1;
            }
        } else if measurements(summary).is_some_and(|(hits, _, _)| hits > 0) {
            let Some((start, count)) = net_start.take() else { continue };
            out.push(Incident {
                title: "Без ответов с устройства".into(),
                detail: format!(
                    "ни один хост не ответил ({count} проверк{}) · с {start} · снова ответили {when} · причина неизвестна",
                    if count == 1 { "а" } else { "и" }
                ),
                ongoing: false,
                start_min: parse_when(start).unwrap_or(i as i64),
                duration_min: match (parse_when(start), parse_when(when)) {
                    (Some(a), Some(b)) if b > a => Some(b - a),
                    _ => None,
                },
                cause: String::new(),
            });
        }
    }
    if let Some((start, count)) = net_start {
        out.push(Incident {
            title: "Без ответов с устройства".into(),
            detail: format!(
                "ни один хост не ответил ({count} проверк{}) · с {start} · в последней проверке ответов не было; причина неизвестна",
                if count == 1 { "а" } else { "и" }
            ),
            ongoing: true,
            start_min: parse_when(start).unwrap_or(i64::MAX),
            duration_min: None,
            cause: String::new(),
        });
    }
    // Инциденты сервисов по переходам отвечал -> не отвечал -> отвечал.
    for entry in entries.iter().filter(|e| e.host.is_some()) {
        let mut state: Option<bool> = None;
        let mut open: Option<(String, String, bool)> = None; // начало, причина, первая запись
        let mut last_when = String::new();
        for (when, summary) in &checks {
            if all_down(summary) {
                continue;
            }
            let Some((_, ms, cause)) = history_details(summary)
                .into_iter()
                .find(|(n, _, _)| n == entry.name)
            else {
                continue;
            };
            last_when = (*when).clone();
            if ms.is_some() {
                if let Some((start, cause, first)) = open.take() {
                    let dur_min = match (parse_when(&start), parse_when(when)) {
                        (Some(a), Some(b)) if b > a => Some(b - a),
                        _ => None,
                    };
                    let dur = dur_min
                        .map(|m| format!(" · между проверками {}", duration_phrase(m)))
                        .unwrap_or_default();
                    out.push(Incident {
                        title: entry.name.into(),
                        detail: format!(
                            "{} {start} · снова ответил {when}{dur}{}",
                            if first {
                                "уже не отвечал при первой записи"
                            } else {
                                "перестал отвечать"
                            },
                            if cause.is_empty() {
                                String::new()
                            } else {
                                format!(" · причина: {cause}")
                            }
                        ),
                        ongoing: false,
                        start_min: parse_when(&start).unwrap_or(0),
                        duration_min: dur_min,
                        cause: cause.clone(),
                    });
                }
                state = Some(true);
            } else {
                if state != Some(false) {
                    open = Some(((*when).clone(), cause, state.is_none()));
                }
                state = Some(false);
            }
        }
        if let Some((start, cause, first)) = open {
            out.push(Incident {
                title: entry.name.into(),
                detail: format!(
                    "{} {start} · по последней проверке ({last_when}) не отвечает{}",
                    if first {
                        "уже не отвечал при первой записи"
                    } else {
                        "перестал отвечать"
                    },
                    if cause.is_empty() {
                        String::new()
                    } else {
                        format!(" · причина: {cause}")
                    }
                ),
                ongoing: true,
                start_min: parse_when(&start).unwrap_or(i64::MAX),
                duration_min: None,
                cause,
            });
        }
    }
    // Фоновая проверка пишет переходы GLM/Groq/Cloudflare в лог
    // "дата\tимя\t0|1"; пары падение/восстановление — тоже инциденты.
    let mut monitor_open: std::collections::HashMap<String, String> = Default::default();
    for line in monitor_log.lines() {
        let mut parts = line.split('\t');
        let (Some(when), Some(name), Some(up)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if up == "0" {
            monitor_open
                .entry(name.to_owned())
                .or_insert_with(|| when.to_owned());
        } else if up == "1" {
            if let Some(start) = monitor_open.remove(name) {
                let dur_min = match (parse_when(&start), parse_when(when)) {
                    (Some(a), Some(b)) if b > a => Some(b - a),
                    _ => None,
                };
                let dur = dur_min
                    .map(|m| format!(" · между проверками {}", duration_phrase(m)))
                    .unwrap_or_default();
                out.push(Incident {
                    title: name.to_owned(),
                    detail: format!(
                        "фоновая проверка: перестал отвечать {start} · снова ответил {when}{dur}"
                    ),
                    ongoing: false,
                    start_min: parse_when(&start).unwrap_or(0),
                    duration_min: dur_min,
                    cause: String::new(),
                });
            }
        }
    }
    for (name, start) in monitor_open {
        out.push(Incident {
            title: name,
            detail: format!(
                "фоновая проверка: перестал отвечать {start} · восстановления ещё не было"
            ),
            ongoing: true,
            start_min: parse_when(&start).unwrap_or(i64::MAX),
            duration_min: None,
            cause: String::new(),
        });
    }
    out.sort_by(|a, b| b.start_min.cmp(&a.start_min));
    out
}
fn incidents_stats_line(list: &[Incident], history_len: usize) -> String {
    if history_len == 0 && list.is_empty() {
        return String::new();
    }
    let ongoing = list.iter().filter(|i| i.ongoing).count();
    let mut out = format!(
        "По {history_len} проверкам из приложения и фоновой проверке: инцидентов {} · сейчас не отвечают: {ongoing}.",
        list.len()
    );
    if let Some(longest) = list
        .iter()
        .filter_map(|i| i.duration_min.map(|m| (m, &i.title)))
        .max()
    {
        out.push_str(&format!(
            " Самый долгий закрытый: {} ({} между проверками).",
            longest.1,
            duration_phrase(longest.0)
        ));
    }
    // Самая частая известная причина и повторные падения одного сервиса.
    let mut causes: Vec<(&str, usize)> = Vec::new();
    for incident in list.iter().filter(|i| !i.cause.is_empty()) {
        match causes.iter_mut().find(|(c, _)| *c == incident.cause) {
            Some((_, n)) => *n += 1,
            None => causes.push((&incident.cause, 1)),
        }
    }
    if let Some((cause, n)) = causes.iter().max_by_key(|(_, n)| *n) {
        if *n > 1 {
            out.push_str(&format!(" Частая причина: {cause} ({n} раз)."));
        }
    }
    let mut titles: Vec<(&str, usize)> = Vec::new();
    for incident in list {
        match titles.iter_mut().find(|(t, _)| *t == incident.title) {
            Some((_, n)) => *n += 1,
            None => titles.push((&incident.title, 1)),
        }
    }
    if let Some((title, n)) = titles.iter().max_by_key(|(_, n)| *n) {
        if *n > 1 {
            out.push_str(&format!(" Чаще всех падал: {title} ({n} раза)."));
        }
    }
    out.push_str(" Момент падения между проверками точно не известен.");
    out
}
fn copy_journal_text(list: &[Incident], history_len: usize) -> String {
    let mut out = format!(
        "Orbit · журнал инцидентов · {}\n{}\n",
        journal_time_utc9(),
        incidents_stats_line(list, history_len)
    );
    for incident in list.iter().take(20) {
        out.push_str(&format!(
            "{} {} — {}\n",
            if incident.ongoing { "✗" } else { "·" },
            incident.title,
            incident.detail
        ));
    }
    out
}
/// Тип сети телефона в момент проверки. Коды даёт Platform.networkKind:
/// сравнение Wi-Fi / мобильной / VPN строится только по записанным проверкам,
/// старые записи без пометки честно попадают в «не записана».
fn network_label(code: i32) -> &'static str {
    match code {
        1 => "Wi-Fi",
        2 => "мобильная",
        3 => "VPN",
        4 => "VPN поверх Wi-Fi",
        5 => "VPN поверх мобильной",
        6 => "другая сеть",
        _ => "не определена",
    }
}
fn summary_network(summary: &str) -> &str {
    summary
        .strip_prefix("сеть: ")
        .and_then(|rest| rest.split_once(" · "))
        .map(|(label, _)| label)
        .unwrap_or("не записана")
}
struct HeatCellData {
    hour: i32,
    level: i32, // 0 нет данных, 1 плохо, 2 средне, 3 хорошо
    label: String,
}
/// Тепловая карта надёжности по часам (UTC+9): доля ответивших хостов
/// в проверках этого часа. Пустой час — не ноль, а «проверок не было».
fn heatmap(history: &[(String, String)]) -> (Vec<HeatCellData>, String) {
    let mut hits = [0i32; 24];
    let mut probes = [0i32; 24];
    let mut checks = [0i32; 24];
    for (when, summary) in history {
        let Some(hour) = when
            .split_once(' ')
            .and_then(|(_, t)| t.split_once(':'))
            .and_then(|(h, _)| h.parse::<usize>().ok())
            .filter(|h| *h < 24)
        else {
            continue;
        };
        if let Some((h, total, _)) = measurements(summary) {
            hits[hour] += h;
            probes[hour] += total;
            checks[hour] += 1;
        }
    }
    let cells: Vec<HeatCellData> = (0..24)
        .map(|hour| {
            if probes[hour] == 0 {
                HeatCellData { hour: hour as i32, level: 0, label: "—".into() }
            } else {
                let pct = hits[hour] * 100 / probes[hour];
                HeatCellData {
                    hour: hour as i32,
                    level: if pct >= 90 { 3 } else if pct >= 60 { 2 } else { 1 },
                    label: format!("{pct}%"),
                }
            }
        })
        .collect();
    let rated: Vec<(usize, i32)> = (0..24)
        .filter(|h| probes[*h] > 0)
        .map(|h| (h, hits[h] * 100 / probes[h]))
        .collect();
    if rated.is_empty() {
        return (
            cells,
            "Тепловая карта по часам появится после проверок: пока данных нет.".into(),
        );
    }
    let best = rated.iter().max_by_key(|(_, pct)| *pct).unwrap();
    let worst = rated.iter().min_by_key(|(_, pct)| *pct).unwrap();
    let total_checks: i32 = checks.iter().sum();
    (
        cells,
        format!(
            "Доля ответивших хостов по часу проверки (UTC+9), всего проверок: {total_checks}. Лучше всего в {:02}:00 ({}%, проверок {}), хуже всего в {:02}:00 ({}%, проверок {}). Пустая клетка — проверок в этот час не было, а не ноль надёжности.",
            best.0, best.1, checks[best.0], worst.0, worst.1, checks[worst.0]
        ),
    )
}
/// Сравнение сетей по записанной истории: где именно связь убивает доступ.
fn network_stats_line(history: &[(String, String)]) -> String {
    const ORDER: [&str; 8] = [
        "Wi-Fi",
        "мобильная",
        "VPN поверх Wi-Fi",
        "VPN поверх мобильной",
        "VPN",
        "другая сеть",
        "не определена",
        "не записана",
    ];
    let mut lines: Vec<String> = Vec::new();
    for label in ORDER {
        let mut checks = 0u32;
        let mut hits = 0i32;
        let mut probes = 0i32;
        let mut ms_sum = 0u128;
        let mut ms_n = 0u128;
        for (_, summary) in history {
            if summary_network(summary) != label {
                continue;
            }
            checks += 1;
            if let Some((h, total, _)) = measurements(summary) {
                hits += h;
                probes += total;
            }
            for (_, ms, _) in history_details(summary) {
                if let Some(ms) = ms.filter(|v| *v > 0) {
                    ms_sum += ms;
                    ms_n += 1;
                }
            }
        }
        if checks == 0 {
            continue;
        }
        let mut line = format!("{label}: проверок {checks}");
        if probes > 0 {
            line.push_str(&format!(" · отвечали {}%", hits * 100 / probes));
        }
        if ms_n > 0 {
            line.push_str(&format!(" · средний пинг {} мс", ms_sum / ms_n));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "Сравнение сетей по истории (тип сети записывается с версии 1.7.0):\n",
    );
    out.push_str(&lines.join("\n"));
    if lines.iter().any(|l| l.starts_with("не записана")) {
        out.push_str("\nСтарые проверки без пометки сети в сравнение Wi-Fi/мобильной/VPN не входят.");
    }
    out
}
fn copy_history_text(
    entries: &[Entry],
    history: &[(String, String)],
    monitor_log: &str,
) -> String {
    let (_, heat_line) = heatmap(history);
    let mut out = format!(
        "Orbit · история проверок · {}\n{}\n{}\n{}\n\n",
        journal_time_utc9(),
        history_stats_line(entries, history),
        heat_line,
        network_stats_line(history)
    );
    for (when, summary) in history.iter().take(50) {
        out.push_str(&format!("{when} · {summary}\n"));
    }
    let list = incidents(entries, history, monitor_log);
    if !list.is_empty() {
        out.push_str("\n");
        out.push_str(&copy_journal_text(&list, history.len()));
    }
    out
}
fn lines_for(text: &str, chars_per_line: usize) -> i32 {
    let n = text.chars().count().max(1);
    ((n + chars_per_line - 1) / chars_per_line) as i32
}
fn detail_height(e: &Entry, stats: &str, limit: &str, chart_label: &str, has_chart: bool) -> i32 {
    // С запасом: кнопка «Проверить этот сервис» не должна клиппиться
    // на узком экране и при увеличенном системном шрифте.
    let mut h = 16
        + lines_for(&format!("{} · {}", e.status, e.detail), 34) * 20
        + 8
        + lines_for(&format!("Лимиты: {limit}"), 42) * 17
        + 8
        + lines_for(&e.ping, 42) * 17;
    if !stats.is_empty() {
        h += 8 + lines_for(stats, 42) * 17;
    }
    if e.host.is_some() {
        // Подпись графика и, если замеров хватает, сама линия 40px.
        h += 8 + lines_for(chart_label, 42) * 17;
        if has_chart {
            h += 48;
        }
        h += 8 + 40;
    }
    (h + 24).max(136)
}
fn cloudflare_reset_left() -> (u64, u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let left = 86_400 - (now % 86_400);
    (left / 3600, (left % 3600) / 60)
}
fn cloudflare_reset_line() -> String {
    let (h, m) = cloudflare_reset_left();
    format!("Новый день UTC через {h} ч {m:02} мин; это не подтверждение сброса личного лимита")
}
/// A feed can supply an optional quota note. Orbit never queries private accounts.
fn effective_limit(e: &Entry) -> String { e.limit.clone() }
fn limits_line() -> String {
    "Личный остаток и тариф неизвестны. В карточке показывается только примечание из настроенного снимка.".into()
}
fn diag_line(monitor: bool) -> String {
    let code = platform_network_kind();
    let net = match code {
        3 | 4 | 5 => format!(
            "сеть: {} (российские сервисы могут резаться VPN)",
            network_label(code)
        ),
        0 => "сеть: не определена или нет интернета".into(),
        _ => format!("сеть: {}", network_label(code)),
    };
    format!(
        "{net}\n{}\nфоновая проверка: {}",
        cloudflare_reset_line(),
        if monitor { "вкл, раз в час" } else { "выкл" }
    )
}
fn copy_summary_text(entries: &[Entry]) -> String {
    let mut out = format!(
        "Orbit {} · {}\n{}\n",
        journal_time_utc9(),
        recommendation(entries),
        summary_line(entries)
    );
    for e in entries {
        let mark = match e.ping_state {
            1 => "✓",
            2 => "✗",
            _ => "·",
        };
        out.push_str(&format!("{mark} {} — {} ({})\n", e.name, e.status, e.ping));
    }
    out
}

// ---------------------------------------------------------------- ui glue
fn recommendation(entries: &[Entry]) -> String {
    if entries.iter().all(|e| e.state == UNKNOWN) {
        let measured = entries.iter().filter(|e| e.ping_state != 0).count();
        let replied = entries.iter().filter(|e| e.ping_state == 1).count();
        return if measured == 0 {
            "Оценок из источника пока нет. Можно проверить хосты с этого устройства.".into()
        } else {
            format!("Хосты ответили: {replied}/{measured}. Работу моделей и личные аккаунты не проверяли.")
        };
    }
    let free = ["glm", "groq", "cloudflare"];
    let measured: Vec<&Entry> = entries
        .iter()
        .filter(|e| free.contains(&e.id) && e.state == 0 && e.ping_state == 1)
        .collect();
    if let Some(best) = measured.iter().min_by_key(|e| e.ping_ms.unwrap_or(u128::MAX)) {
        return format!(
            "По снимку доступен: {} · хост ответил за {} мс",
            best.name,
            best.ping_ms.unwrap_or(0)
        );
    }
    let any_measured = entries.iter().any(|e| e.ping_state != 0);
    if any_measured && entries.iter().any(|e| e.host.is_some() && e.ping_state == 0) {
        return "Не все результаты получены. Вывод об остальных хостах пока делать рано.".into();
    }
    let any_ok = entries.iter().any(|e| e.ping_state == 1);
    if any_measured && !any_ok {
        return "Ни один проверенный хост не ответил с этого устройства. Причина неизвестна.".into();
    }
    if any_measured {
        return "Проверка хостов завершена. Ответ хоста не гарантирует, что модель отвечает.".into();
    }
    for id in ["groq", "glm", "cloudflare"] {
        if let Some(e) = entries.iter().find(|e| e.id == id && e.state == 0) {
            return format!(
                "Сейчас по снимку: {}. Нажми «Проверить» для живого выбора",
                e.name
            );
        }
    }
    "По снимку рекомендуемые сервисы недоступны или нет оценки. Можно проверить хосты.".into()
}

// A worker can exit without a receipt. Preserve actual replies, but never leave
// pending labels or synthesize a failed probe for a host we did not measure.
fn mark_interrupted(ui: &AppWindow, entries: &mut [Entry], history: &[(String,String)], settings: &Settings) {
    ui.set_checking(false);
    ui.set_interrupted(true);
    let single = usize::try_from(ui.get_single_index()).ok();
    for (i,e) in entries.iter_mut().enumerate() {
        if e.host.is_some() && e.ping_state == 0 && single.is_none_or(|selected| selected == i) {
            e.ping = "TCP: замер не завершён".into();
            e.ping_ms = None;
        }
    }
    refresh_items(ui, entries, history, settings);
    ui.set_updated("Проверка прервана. Неполный результат в историю не записан.".into());
}
fn refresh_items(ui: &AppWindow, entries: &[Entry], history: &[(String, String)], settings: &Settings) {
    ui.set_diag(diag_line(settings.monitor).into());
    ui.set_limits(limits_line().into());
    let selected = usize::try_from(ui.get_single_index()).ok().and_then(|i| entries.get(i));
    let recommendation_text = if ui.get_interrupted() {
        "Проверка прервана. Без замера нельзя сделать вывод о хосте.".into()
    } else { match selected {
        Some(e) => match e.ping_state {
            1 => format!("{}: хост ответил. Это не проверка работы модели.", e.name),
            2 => format!("{}: хост не ответил с этого устройства. Причина не установлена.", e.name),
            _ => format!("Проверяется только {}.", e.name),
        },
        None => recommendation(entries),
    }};
    ui.set_recommendation(recommendation_text.into());
    ui.set_service_count(entries.len() as i32);
    ui.set_host_count(entries.iter().filter(|e| e.host.is_some()).count() as i32);
    ui.set_measured(selected.map_or_else(|| entries.iter().filter(|e| e.ping_state != 0).count() as i32, |e| i32::from(e.ping_state != 0)));
    ui.set_reached(selected.map_or_else(|| entries.iter().filter(|e| e.ping_state == 1).count() as i32, |e| i32::from(e.ping_state == 1)));
    let only_working = ui.get_only_working();
    let items: Vec<AiItem> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !only_working || e.state == 0)
        .map(|(idx, e)| {
            let stats = stats_for(e.name, history);
            let limit = effective_limit(e);
            let (chart, chart_label) = if e.host.is_some() {
                chart_for(e.name, history)
            } else {
                (String::new(), String::new())
            };
            AiItem {
            idx: idx as i32,
            name: e.name.into(),
            model: e.model.clone().into(),
            status: e.status.clone().into(),
            detail: e.detail.clone().into(),
            limit: limit.clone().into(),
            host: e.host.unwrap_or("").into(),
            ping: e.ping.clone().into(),
            state: e.state,
            ping_state: e.ping_state,
            detail_h: detail_height(e, &stats, &limit, &chart_label, !chart.is_empty()),
            stats: stats.into(),
            chart: chart.into(),
            chart_label: chart_label.into(),
            }
        })
        .collect();
    ui.set_items(ModelRc::new(Rc::new(VecModel::from(items))));
    ui.set_summary(summary_line(entries).into());
}

/// Parse only our stored aggregate, never infer provider identities from a count.
/// Old and new TSV records remain readable; unknown summaries remain verbatim.
fn measurements(text: &str) -> Option<(i32, i32, &str)> {
    let (_, tail) = text.rsplit_once(" · хосты отвечают ")?;
    let (counts, timing) = tail.split_once(" · ")?;
    let (hits, total) = counts.split_once('/')?;
    let hits = hits.parse::<i32>().ok()?;
    let total = total.parse::<i32>().ok()?;
    if !(1..=24).contains(&total) || !(0..=total).contains(&hits) {
        return None;
    }
    Some((hits, total, timing))
}
fn refresh_history(
    ui: &AppWindow,
    entries: &[Entry],
    history: &[(String, String)],
    monitor_log: &str,
) {
    let list = incidents(entries, history, monitor_log);
    ui.set_incidents_stats(incidents_stats_line(&list, history.len()).into());
    let incident_items: Vec<IncidentItem> = list
        .iter()
        .take(20)
        .map(|incident| IncidentItem {
            title: incident.title.clone().into(),
            detail: incident.detail.clone().into(),
            ongoing: incident.ongoing,
            h: (44 + lines_for(&incident.detail, 44) * 16).max(76),
        })
        .collect();
    ui.set_incidents(ModelRc::new(Rc::new(VecModel::from(incident_items))));
    let (cells, heat_line) = heatmap(history);
    ui.set_heat_line(heat_line.into());
    let chunk = |range: std::ops::Range<usize>| {
        ModelRc::new(Rc::new(VecModel::from(
            cells[range]
                .iter()
                .map(|c| HeatCell {
                    hour: c.hour,
                    level: c.level,
                    label: c.label.clone().into(),
                })
                .collect::<Vec<_>>(),
        )))
    };
    ui.set_heat_a(chunk(0..8));
    ui.set_heat_b(chunk(8..16));
    ui.set_heat_c(chunk(16..24));
    ui.set_network_stats(network_stats_line(history).into());
    // На экране последние 50 записей; аналитика и журнал считают все.
    let items: Vec<HistoryItem> = history
        .iter()
        .take(50)
        .map(|(when, summary)| {
            let (hits, probes, timing) = measurements(summary).unwrap_or((0, 0, ""));
            HistoryItem {
                when: when.clone().into(),
                summary: summary.clone().into(),
                hits,
                probes,
                timing: timing.into(),
                h: (52 + lines_for(summary, 46) * 16).max(104),
            }
        })
        .collect();
    ui.set_history(ModelRc::new(Rc::new(VecModel::from(items))));
}

fn live_check(hosts: Hosts, tx: Sender<Msg>) {
    let status_tx = tx.clone();
    let status_thread = std::thread::spawn(move || fetch_statuses(&status_tx));
    check_hosts(hosts, &tx);
    let _ = status_thread.join();
    let _ = tx.send(Msg::Done);
}
fn single_check(hosts: Hosts, tx: Sender<Msg>) {
    check_hosts(hosts, &tx);
    let _ = tx.send(Msg::Done);
}
/// Halftone-облака макета v3: одна текстура точек, генерируется один раз
/// при старте (не перерисовывается каждый кадр). Точки 1–2px при шаге 5px
/// в логических координатах (текстура 2x), непрозрачность не выше 50%,
/// плотность по шуму, книзу облака растворяются. Живость даёт одна
/// медленная волна всей текстуры в Slint (±2px, 16s).
fn halftone_clouds(light: bool) -> Image {
    let (w, h) = (720u32, 720u32);
    let mut buf = SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let px = buf.make_mut_slice();
    let noise = |x: f32, y: f32| -> f32 {
        let sd = 2.0f32;
        (x * 0.021 + sd).sin() * (y * 0.017 - sd * 1.3).cos()
            + ((x + y) * 0.008 + sd * 2.0).sin()
            + (((x - 180.0).powi(2) + (y - 150.0).powi(2)).sqrt() * 0.012 - sd).cos()
    };
    // Логические координаты макета 360x740, текстура в 2 раза плотнее.
    // Сцена только сверху: в макете точки до 470 из 740 высоты и
    // растворяются к 500; здесь текстура на верхние 64% экрана,
    // поэтому граница — 360 логических px, растворение к 380.
    let mut ly = 4.0f32;
    let mut row = 0u32;
    while ly < 360.0 {
        // Сдвиг нечётных рядов на полшага: сетка не читается таблицей.
        let mut lx = if row % 2 == 0 { 4.0f32 } else { 6.5f32 };
        while lx < 360.0 {
            let fade = (1.0 - ly / 380.0).max(0.0);
            let d = (noise(lx, ly) - 0.15) * fade;
            if d > 0.0 {
                let alpha = if light {
                    (0.10 + d * 0.18).min(0.42)
                } else {
                    (0.12 + d * 0.22).min(0.50)
                };
                let r = (d * 1.5).min(2.0) * 1.7; // радиус в пикселях текстуры
                let (cx, cy) = (lx * 2.0, ly * 2.0);
                let (x0, x1) = ((cx - r).max(0.0) as u32, ((cx + r) as u32).min(w - 1));
                let (y0, y1) = ((cy - r).max(0.0) as u32, ((cy + r) as u32).min(h - 1));
                let v: u8 = if light { 20 } else { 240 };
                for yy in y0..=y1 {
                    for xx in x0..=x1 {
                        let dx = xx as f32 - cx;
                        let dy = yy as f32 - cy;
                        if dx * dx + dy * dy <= r * r {
                            let i = (yy * w + xx) as usize;
                            let a = (alpha * 255.0) as u8;
                            if a > px[i].a {
                                px[i] = slint::Rgba8Pixel { r: v, g: v, b: v, a };
                            }
                        }
                    }
                }
            }
            lx += 5.0;
        }
        ly += 5.0;
        row += 1;
    }
    Image::from_rgba8(buf)
}

type CheckFn = fn(Hosts, Sender<Msg>);
fn make_ui(check: CheckFn, dir: io::Result<PathBuf>) -> (AppWindow, Rc<Timer>) {
    make_ui_with_checks(check, single_check, dir)
}
fn make_ui_with_checks(check: CheckFn, check_one: CheckFn, dir: io::Result<PathBuf>) -> (AppWindow, Rc<Timer>) {
    let ui = AppWindow::new().expect("create window");
    ui.set_app_version(VERSION_NAME.into());
    ui.set_bg_dark(halftone_clouds(false));
    ui.set_bg_light(halftone_clouds(true));
    let entries = Rc::new(RefCell::new(initial_entries()));
    let persisted = match &dir {
        Ok(dir) => history::load(&dir.join("history.tsv")),
        Err(e) => Err(io::Error::other(e.to_string())),
    };
    let storage_ok = persisted.is_ok();
    if let Err(e) = &persisted {
        ui.set_history_error(
            format!("Не удалось прочитать историю: {e}. Старый файл не изменён.").into(),
        );
    }
    let history = Rc::new(RefCell::new(persisted.unwrap_or_default()));
    let settings = Rc::new(RefCell::new(match &dir {
        Ok(dir) => Settings::load(dir),
        Err(_) => Settings::default(),
    }));
    {
        let st = settings.borrow();
        ui.set_light(st.light);
        ui.set_only_working(st.only_working);
        ui.set_autocheck(st.autocheck);
        ui.set_monitor(st.monitor);
        if st.light {
            platform_set_light(true);
        }
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        ui.on_history_opened(move || {
            if let Some(ui) = ui_weak.upgrade() {
                refresh_history(&ui, &entries.borrow(), &history.borrow(), &platform_monitor_log());
            }
        });
    }
    let offer = Rc::new(RefCell::new(None::<channel::Release>));
    // Путь уже скачанного APK: повторное нажатие ставит его без скачивания.
    let ready = Rc::new(RefCell::new(None::<String>));
    ui.set_update_enabled(configured_channel().is_some());
    ui.set_update_status(
        if configured_channel().is_some() {
            "по запросу"
        } else {
            "канал не настроен"
        }
        .into(),
    );
    ui.set_update_label("Проверить обновление".into());
    let rx: Rc<RefCell<Option<Receiver<Msg>>>> = Rc::new(RefCell::new(None));
    let rx_update: Rc<RefCell<Option<Receiver<Msg>>>> = Rc::new(RefCell::new(None));
    let total = Rc::new(Cell::new(0usize));
    let done = Rc::new(Cell::new(0usize));
    let check_network = Rc::new(Cell::new(0i32));

    refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
    refresh_history(&ui, &entries.borrow(), &history.borrow(), &platform_monitor_log());
    ui.set_history_stats(
        history_stats_line(&entries.borrow(), &history.borrow()).into(),
    );
    ui.set_updated(if STATUS_URL.and_then(|s| channel::endpoint(s).ok()).is_some() {
        "Каталог: оценок пока нет. «Проверить» запросит настроенный источник и отдельно проверит хосты."
    } else {
        "Каталог без снимка. Можно проверить хосты с этого устройства."
    }.into());

    let dir_path: Option<PathBuf> = dir.as_ref().ok().cloned();
    // Опрос канала результатов в UI-потоке.
    let poll = Rc::new(Timer::default());
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let rx = rx.clone();
        let rx_update = rx_update.clone();
        let total = total.clone();
        let done = done.clone();
        let weak_poll = Rc::downgrade(&poll);
        let check_network = check_network.clone();
        let offer = offer.clone();
        let ready = ready.clone();
        let settings = settings.clone();
        poll.start(TimerMode::Repeated, Duration::from_millis(120), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut finished = false;
            let mut interrupted = false;
            let mut changed = false;
            let mut pending_update = None;
            if let Some(receiver) = rx_update.borrow_mut().take() {
                match receiver.try_recv() {
                    Ok(Msg::Offer(release)) => {
                        ui.set_update_label("Скачать и установить".into());
                        ui.set_update_status(format!("версия {}", release.name).into());
                        *offer.borrow_mut() = Some(release);
                        *ready.borrow_mut() = None;
                        ui.set_updating(false);
                    }
                    Ok(Msg::UpdateStatus(text)) => {
                        ui.set_update_status(text.into());
                        ui.set_updating(false);
                    }
                    Ok(Msg::DownloadFailed(release, error)) => {
                        ui.set_update_label("Скачать и установить".into());
                        ui.set_update_status(
                            format!("не скачалось: {error}. Нажми ещё раз").into(),
                        );
                        *offer.borrow_mut() = Some(release);
                        ui.set_updating(false);
                    }
                    Ok(Msg::UpdateReady(release, path)) => {
                        // Сохраняем offer и путь: если Android сначала попросит
                        // разрешение, повторное нажатие поставит этот же файл.
                        *offer.borrow_mut() = Some(release);
                        *ready.borrow_mut() = Some(path.clone());
                        ui.set_update_label("Установить обновление".into());
                        let status = install_update(&path)
                            .map(|_| INSTALL_HINT.to_owned())
                            .unwrap_or_else(|e| e);
                        ui.set_update_status(status.into());
                        ui.set_updating(false);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        pending_update = Some(receiver);
                    }
                    _ => {
                        ui.set_updating(false);
                        ui.set_update_status("проверка прервана".into());
                    }
                }
            }
            if let Some(receiver) = pending_update {
                *rx_update.borrow_mut() = Some(receiver);
            }
            {
                let guard = rx.borrow();
                let Some(receiver) = guard.as_ref() else {
                    if !ui.get_updating() {
                        if let Some(t) = weak_poll.upgrade() {
                            t.stop();
                        }
                    }
                    return;
                };
                loop {
                    let msg = match receiver.try_recv() {
                        Ok(msg) => msg,
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            interrupted = !finished;
                            break;
                        }
                    };
                    match msg {
                        Msg::Ping { idx, text, ok, ms } => {
                            let mut list = entries.borrow_mut();
                            if let Some(e) = list.get_mut(idx) {
                                changed = true;
                                e.ping = text;
                                e.ping_state = if ok { 1 } else { 2 };
                                e.ping_ms = ms;
                            }
                            done.set(done.get() + 1);
                        }
                        Msg::Status {
                            id,
                            status,
                            detail,
                            state,
                            limit,
                        } => {
                            let mut list = entries.borrow_mut();
                            if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                                changed = true;
                                e.status = status;
                                if !detail.is_empty() {
                                    e.detail = detail;
                                }
                                if let Some(limit) = limit {
                                    e.limit = limit;
                                }
                                e.state = state;
                            }
                        }
                        Msg::Updated(text) => ui.set_updated(text.into()),
                        Msg::Done => finished = true,
                        Msg::Offer(_) | Msg::UpdateStatus(_) | Msg::DownloadFailed(..) | Msg::UpdateReady(..) => {}
                    }
                }
            }
            if total.get() > 0 {
                ui.set_progress(done.get() as f32 / total.get() as f32);
            }
            if changed {
                refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
            }
            if interrupted || (finished && done.get() != total.get()) {
                *rx.borrow_mut() = None;
                mark_interrupted(&ui, &mut entries.borrow_mut(), &history.borrow(), &settings.borrow());
                return;
            }
            if finished {
                ui.set_checking(false);
                ui.set_progress(1.0);
                *rx.borrow_mut() = None;
                if total.get() <= 1 {
                    // A single card is not a fresh sample of the three widget providers
                    // or of the eight hosts in a history receipt.
                    return;
                }
                let list = entries.borrow();
                let reachable = list.iter().filter(|e| e.ping_state == 1).count();
                let pinged = list.iter().filter(|e| e.host.is_some()).count();
                let ms: Vec<u128> = list.iter().filter_map(|e| e.ping_ms).collect();
                let avg = if ms.is_empty() {
                    "—".to_string()
                } else {
                    format!("{} мс", ms.iter().sum::<u128>() / ms.len() as u128)
                };
                let details: Vec<String> = list
                    .iter()
                    .filter(|e| e.host.is_some())
                    .map(|e| match (e.ping_state, e.ping_ms) {
                        (1, Some(ms)) => format!("{} {ms} мс", e.name),
                        (1, None) => format!("{} ✓", e.name),
                        _ => format!("{} ✗ ({})", e.name, short_cause(&e.ping)),
                    })
                    .collect();
                let summary = format!(
                    "сеть: {} · {} · хосты отвечают {}/{} · среднее время TCP {} · {}",
                    network_label(check_network.get()),
                    summary_line(&list),
                    reachable,
                    pinged,
                    avg,
                    details.join(", ")
                );
                let widget_ok = list
                    .iter()
                    .filter(|e| ["glm", "groq", "cloudflare"].contains(&e.id) && e.ping_state == 1)
                    .count();
                let widget_summary = list
                    .iter()
                    .filter(|e| ["glm", "groq", "cloudflare"].contains(&e.id))
                    .map(|e| {
                        format!(
                            "{} {}",
                            e.name.split(' ').next().unwrap_or(e.name),
                            if e.ping_state == 1 { "✓" } else { "✗" }
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ");
                drop(list);
                let mut hist = history.borrow_mut();
                hist.insert(0, (journal_time_utc9(), summary));
                hist.truncate(history::MAX_ROWS);
                if storage_ok {
                    match dir
                        .as_ref()
                        .map_err(|e| io::Error::other(e.to_string()))
                        .and_then(|dir| history::save(&dir.join("history.tsv"), &hist))
                    {
                        Ok(()) => ui.set_history_error("".into()),
                        Err(e) => ui
                            .set_history_error(format!("Не удалось сохранить историю: {e}").into()),
                    }
                }
                drop(hist);
                // Виджет показывает и ручную проверку, а не только фоновую.
                platform_record_check(&widget_summary, widget_ok as i32, 3);
                refresh_history(&ui, &entries.borrow(), &history.borrow(), &platform_monitor_log());
                ui.set_history_stats(
                    history_stats_line(&entries.borrow(), &history.borrow()).into(),
                );
                refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
            }
        });
    }
    poll.stop();

    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let settings = settings.clone();
        let rx = rx.clone();
        let poll = poll.clone();
        let total = total.clone();
        let done = done.clone();
        let check_network = check_network.clone();
        ui.on_check_all(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_checking() {
                return;
            }
            let hosts: Vec<(usize, &'static str)> = {
                let mut list = entries.borrow_mut();
                let mut hosts = Vec::new();
                for (idx, e) in list.iter_mut().enumerate() {
                    e.ping_ms = None;
                    match e.host {
                        Some(h) => {
                            e.ping = format!("пинг: проверяю… · {h}");
                            e.ping_state = 0;
                            hosts.push((idx, h));
                        }
                        None => {
                            e.ping = "пинг: — (нет публичного API-хоста)".into();
                            e.ping_state = 0;
                        }
                    }
                }
                hosts
            };
            check_network.set(platform_network_kind());
            ui.set_interrupted(false);
            ui.set_single_index(-1);
            refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
            ui.set_checking(true);
            ui.set_progress(0.0);
            total.set(hosts.len());
            done.set(0);

            let (tx, receiver) = channel::<Msg>();
            *rx.borrow_mut() = Some(receiver);
            poll.restart();
            if std::thread::Builder::new()
                .name("orbit-check".into())
                .spawn(move || check(hosts, tx))
                .is_err()
            {
                *rx.borrow_mut() = None;
                mark_interrupted(&ui, &mut entries.borrow_mut(), &history.borrow(), &settings.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let settings = settings.clone();
        let dir = dir_path.clone();
        ui.on_toggle_filter(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            ui.set_only_working(!ui.get_only_working());
            ui.set_opened_index(-1);
            settings.borrow_mut().only_working = ui.get_only_working();
            if let Some(dir) = &dir {
                settings.borrow().save(dir);
            }
            refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
        });
    }
    // Тема, автопроверка, фоновая проверка, копирование сводки.
    {
        let ui_weak = ui.as_weak();
        let settings = settings.clone();
        let dir = dir_path.clone();
        ui.on_toggle_theme(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let light = !ui.get_light();
            ui.set_light(light);
            platform_set_light(light);
            settings.borrow_mut().light = light;
            if let Some(dir) = &dir {
                settings.borrow().save(dir);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let settings = settings.clone();
        let dir = dir_path.clone();
        ui.on_toggle_autocheck(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let on = !ui.get_autocheck();
            ui.set_autocheck(on);
            settings.borrow_mut().autocheck = on;
            if let Some(dir) = &dir {
                settings.borrow().save(dir);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let settings = settings.clone();
        let dir = dir_path.clone();
        ui.on_toggle_monitor(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let on = !ui.get_monitor();
            ui.set_monitor(on);
            platform_set_monitor(on);
            settings.borrow_mut().monitor = on;
            if let Some(dir) = &dir {
                settings.borrow().save(dir);
            }
            refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
        });
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        ui.on_copy_summary(move || {
            let Some(_ui) = ui_weak.upgrade() else { return };
            platform_copy(&copy_summary_text(&entries.borrow()));
        });
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        ui.on_copy_journal(move || {
            let Some(_ui) = ui_weak.upgrade() else { return };
            let list = incidents(&entries.borrow(), &history.borrow(), &platform_monitor_log());
            platform_copy(&copy_journal_text(&list, history.borrow().len()));
        });
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        ui.on_copy_history(move || {
            let Some(_ui) = ui_weak.upgrade() else { return };
            platform_copy(&copy_history_text(
                &entries.borrow(),
                &history.borrow(),
                &platform_monitor_log(),
            ));
        });
    }
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let settings = settings.clone();
        let rx = rx.clone();
        let poll = poll.clone();
        let total = total.clone();
        let done = done.clone();
        ui.on_check_one(move |idx| {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_checking() || idx < 0 {
                return;
            }
            let hosts: Vec<(usize, &'static str)> = {
                let mut list = entries.borrow_mut();
                match list.get_mut(idx as usize) {
                    Some(e) => match e.host {
                        Some(h) => {
                            e.ping = format!("пинг: проверяю… · {h}");
                            e.ping_state = 0;
                            e.ping_ms = None;
                            vec![(idx as usize, h)]
                        }
                        None => return,
                    },
                    None => return,
                }
            };
            ui.set_interrupted(false);
            ui.set_single_index(idx);
            refresh_items(&ui, &entries.borrow(), &history.borrow(), &settings.borrow());
            ui.set_checking(true);
            ui.set_progress(0.0);
            total.set(hosts.len());
            done.set(0);
            let (tx, receiver) = channel::<Msg>();
            *rx.borrow_mut() = Some(receiver);
            poll.restart();
            if std::thread::Builder::new()
                .name("orbit-check-one".into())
                .spawn(move || check_one(hosts, tx))
                .is_err()
            {
                *rx.borrow_mut() = None;
                mark_interrupted(&ui, &mut entries.borrow_mut(), &history.borrow(), &settings.borrow());
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let rx_update = rx_update.clone();
        let poll = poll.clone();
        ui.on_check_update(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_updating() || !ui.get_update_enabled() {
                return;
            }
            // Уже скачанный APK на месте (например, вернулись из настроек
            // разрешения): ставим сразу, без проверки и скачивания заново.
            if ready_to_install(ready.borrow().as_deref()) {
                let path = ready.borrow().clone().unwrap();
                ui.set_update_label("Установить обновление".into());
                let status = install_update(&path)
                    .map(|_| INSTALL_HINT.to_owned())
                    .unwrap_or_else(|e| e);
                ui.set_update_status(status.into());
                return;
            }
            *ready.borrow_mut() = None;
            ui.set_updating(true);
            let selected = offer.borrow_mut().take();
            ui.set_update_label("Проверить обновление".into());
            ui.set_update_status(
                if selected.is_some() {
                    "скачиваю…"
                } else {
                    "проверяю… "
                }
                .into(),
            );
            let (tx, receiver) = channel::<Msg>();
            *rx_update.borrow_mut() = Some(receiver);
            poll.restart();
            if std::thread::Builder::new()
                .name("orbit-update".into())
                .spawn(move || {
                    let result = match selected {
                        Some(release) => download_update(release.clone())
                            .map_err(|e| Msg::DownloadFailed(release, e)),
                        None => check_update().map_err(Msg::UpdateStatus),
                    };
                    let _ = tx.send(result.unwrap_or_else(|m| m));
                })
                .is_err()
            {
                *rx_update.borrow_mut() = None;
                ui.set_updating(false);
                ui.set_update_status("Не удалось запустить обновление".into());
            }
        });
    }

    if settings.borrow().autocheck {
        ui.invoke_check_all();
    }
    (ui, poll)
}
pub fn run() {
    let (ui, _poll) = make_ui(live_check, data_dir());
    ui.run().expect("run ui");
}

#[cfg(target_os = "android")]
thread_local! { static ACTIVITY: RefCell<Option<slint::android::AndroidApp>>=const{RefCell::new(None)}; }

#[cfg(target_os = "android")]
fn install_update(path: &str) -> Result<(), String> {
    ACTIVITY.with(|slot| {
        let app = slot.borrow();
        let app = app.as_ref().ok_or("Activity больше не активна")?;
        // References are borrowed from the current Activity, never carried across recreation.
        unsafe { jni_bridge::install(app.vm_as_ptr().cast(), app.activity_as_ptr().cast(), path) }
    })
}
#[cfg(not(target_os = "android"))]
fn install_update(_path: &str) -> Result<(), String> {
    Err("установка доступна только на Android".into())
}

#[cfg(target_os = "android")]
fn platform_copy(text: &str) {
    ACTIVITY.with(|slot| {
        if let Some(app) = slot.borrow().as_ref() {
            let _ = unsafe {
                jni_bridge::copy_text(app.vm_as_ptr().cast(), app.activity_as_ptr().cast(), text)
            };
        }
    });
}
#[cfg(not(target_os = "android"))]
fn platform_copy(_text: &str) {}

#[cfg(target_os = "android")]
fn platform_set_light(light: bool) {
    ACTIVITY.with(|slot| {
        if let Some(app) = slot.borrow().as_ref() {
            let _ = unsafe {
                jni_bridge::set_light_status_bar(
                    app.vm_as_ptr().cast(),
                    app.activity_as_ptr().cast(),
                    light,
                )
            };
        }
    });
}
#[cfg(not(target_os = "android"))]
fn platform_set_light(_light: bool) {}

#[cfg(target_os = "android")]
fn platform_set_monitor(enabled: bool) {
    ACTIVITY.with(|slot| {
        if let Some(app) = slot.borrow().as_ref() {
            let _ = unsafe {
                jni_bridge::set_monitor(
                    app.vm_as_ptr().cast(),
                    app.activity_as_ptr().cast(),
                    enabled,
                )
            };
        }
    });
}
#[cfg(not(target_os = "android"))]
fn platform_set_monitor(_enabled: bool) {}

#[cfg(target_os = "android")]
fn platform_network_kind() -> i32 {
    ACTIVITY.with(|slot| match slot.borrow().as_ref() {
        Some(app) => unsafe {
            jni_bridge::network_kind(app.vm_as_ptr().cast(), app.activity_as_ptr().cast())
        },
        None => 0,
    })
}
#[cfg(not(target_os = "android"))]
fn platform_network_kind() -> i32 {
    0
}
#[cfg(target_os = "android")]
fn platform_monitor_log() -> String {
    ACTIVITY.with(|slot| match slot.borrow().as_ref() {
        Some(app) => unsafe {
            jni_bridge::monitor_log(app.vm_as_ptr().cast(), app.activity_as_ptr().cast())
        },
        None => String::new(),
    })
}
#[cfg(not(target_os = "android"))]
fn platform_monitor_log() -> String {
    String::new()
}
#[cfg(target_os = "android")]
fn platform_record_check(summary: &str, ok: i32, total: i32) {
    ACTIVITY.with(|slot| {
        if let Some(app) = slot.borrow().as_ref() {
            let _ = unsafe {
                jni_bridge::record_check(
                    app.vm_as_ptr().cast(),
                    app.activity_as_ptr().cast(),
                    summary,
                    ok,
                    total,
                )
            };
        }
    });
}
#[cfg(all(test, not(target_os = "android")))]
thread_local! {
    static TEST_WIDGET_RECORDS: RefCell<Vec<(String, i32, i32)>> = const { RefCell::new(Vec::new()) };
}
#[cfg(not(target_os = "android"))]
fn platform_record_check(_summary: &str, _ok: i32, _total: i32) {
    #[cfg(test)]
    TEST_WIDGET_RECORDS.with(|rows| rows.borrow_mut().push((_summary.into(), _ok, _total)));
}
#[cfg(target_os = "android")]
fn android_log(msg: &str) {
    use std::ffi::CString;
    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
    }
    if let (Ok(tag), Ok(text)) = (CString::new("Shtab"), CString::new(msg)) {
        unsafe {
            __android_log_write(4, tag.as_ptr() as *const u8, text.as_ptr() as *const u8);
        }
    }
}

#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    android_log("android_main: start");
    ACTIVITY.with(|slot| *slot.borrow_mut() = Some(app.clone()));
    if let Some(path) = app.internal_data_path() {
        let _ = DATA_DIR.set(path);
    }
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("panic: {info}");
        android_log(&msg);
        if let Some(dir) = DATA_DIR.get() {
            let _ = std::fs::write(dir.join("crash.log"), &msg);
        }
    }));
    match slint::android::init(app) {
        Ok(()) => android_log("slint init: ok"),
        Err(e) => {
            ACTIVITY.with(|slot| slot.borrow_mut().take());
            android_log(&format!("slint init failed: {e:?}"));
            return;
        }
    }
    run();
    ACTIVITY.with(|slot| slot.borrow_mut().take());
    android_log("run: finished");
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;
    #[test]
    fn downloaded_update_reinstalls_without_redownload() {
        // После выдачи разрешения повторное нажатие ставит тот же файл;
        // если установщик файл уже забрал, готового пути нет.
        assert!(!ready_to_install(None));
        assert!(!ready_to_install(Some("/nonexistent/shtab-update.apk")));
        let dir = std::env::temp_dir().join(format!("orbit-ready-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let apk = dir.join("shtab-update.apk");
        std::fs::write(&apk, b"PK\x03\x04").unwrap();
        assert!(ready_to_install(apk.to_str()));
        assert!(!ready_to_install(dir.to_str())); // каталог — не файл
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn exact_snapshot_and_invalid_feeds() {
        let snapshot = include_bytes!("../status-snapshot.json");
        assert!(parse_feed(snapshot).is_some());
        if option_env!("ORBIT_STATUS_URL").is_none() {
            assert!(STATUS_URL.is_none());
            let (tx, rx) = channel();
            fetch_statuses(&tx);
            assert!(rx.try_recv().is_err());
        }
        let mut doc: serde_json::Value = serde_json::from_slice(snapshot).unwrap();
        doc["items"][0]["id"] = doc["items"][1]["id"].clone();
        assert!(parse_feed(&serde_json::to_vec(&doc).unwrap()).is_none());
        assert!(parse_feed(b"{}").is_none());
    }
    #[test]
    fn timed_out_worker_does_not_spoil_next_check() {
        fn slow(_: &str) -> (String, bool, Option<u128>) {
            std::thread::sleep(Duration::from_millis(100));
            ("late".into(), true, Some(100))
        }
        let (tx, rx) = channel();
        check_hosts_with(
            vec![(0, "orbit-unit.invalid")],
            &tx,
            Duration::from_millis(2),
            slow,
        );
        assert!(
            matches!(rx.try_recv(),Ok(Msg::Ping{ok:false,text,..}) if text.contains("истекло"))
        );
        check_hosts_with(
            vec![(0, "orbit-unit.invalid")],
            &tx,
            Duration::from_millis(2),
            slow,
        );
        assert!(
            matches!(rx.try_recv(),Ok(Msg::Ping{ok:false,text,..}) if text.contains("предыдущий"))
        );
        std::thread::sleep(Duration::from_millis(110));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unknown_legacy_row_cannot_close_a_no_reply_incident() {
        let rows = vec![
            ("23.12.2026 14:00".into(), "старая строка без результата".into()),
            ("23.12.2026 13:00".into(), "снимок · хосты отвечают 0/8 · среднее время TCP —".into()),
        ];
        let list = incidents(&initial_entries(), &rows, "");
        assert_eq!(list.len(), 1);
        assert!(list[0].ongoing && list[0].cause.is_empty());
    }
    #[test]
    fn settings_round_trip() {
        let dir = std::env::temp_dir().join(format!("orbit-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!Settings::load(&dir).light);
        Settings { light: true, only_working: true, autocheck: false, monitor: true }.save(&dir);
        let loaded = Settings::load(&dir);
        assert!(loaded.light && loaded.only_working && !loaded.autocheck && loaded.monitor);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn analytics_from_history_names() {
        let history = vec![
            ("d2".into(), "работают 4 · хосты отвечают 1/2 · среднее время TCP 50 мс · GLM · Zhipu 40 мс, Groq ✗".into()),
            ("d1".into(), "работают 4 · хосты отвечают 2/2 · среднее время TCP 60 мс · GLM · Zhipu 60 мс, Groq 60 мс".into()),
        ];
        assert_eq!(stats_for("GLM · Zhipu", &history), "в истории: отвечал 2/2 · средний пинг 50 мс");
        assert_eq!(stats_for("Groq", &history), "в истории: отвечал 1/2 · средний пинг 60 мс");
        assert_eq!(stats_for("Мой сервис", &history), "");
        let line = history_stats_line(&initial_entries(), &history);
        assert!(line.contains("GLM 2/2") && line.contains("Groq 1/2"), "{line}");
    }
    #[test]
    fn https_decoration_keeps_tcp_truth() {
        fn code(_: &str) -> Option<u16> { Some(404) }
        fn silent(_: &str) -> Option<u16> { None }
        let ok = ("✓ отвечает · 12 мс · h:443".into(), true, Some(12));
        assert!(decorate_https("h", ok.clone(), code).0.contains("HTTPS отвечает (код 404)"));
        let silent_result = decorate_https("h", ok, silent);
        assert!(silent_result.1 && silent_result.0.contains("HTTPS не подтвердился"));
        let fail = ("✗ таймаут".into(), false, None);
        assert_eq!(decorate_https("h", fail.clone(), code), fail);
    }
    #[test]
    fn recommendation_follows_snapshot_state() {
        let mut entries = initial_entries();
        assert!(entries.iter().all(|e| e.state == UNKNOWN));
        assert!(recommendation(&entries).contains("Оценок из источника пока нет"));
        for e in &mut entries {
            if ["glm", "groq", "cloudflare"].contains(&e.id) { e.state = 0; }
        }
        assert!(recommendation(&entries).contains("Groq"));
        for e in entries.iter_mut() {
            if e.id == "groq" { e.state = 2; }
        }
        assert!(recommendation(&entries).contains("GLM"));
        for e in entries.iter_mut() {
            if ["glm", "groq", "cloudflare"].contains(&e.id) { e.state = 2; }
        }
        assert!(recommendation(&entries).contains("недоступны"));
    }
    #[test]
    fn copy_summary_and_detail_height() {
        let entries = initial_entries();
        let text = copy_summary_text(&entries);
        assert!(text.contains("Orbit") && text.contains("GLM · Zhipu"));
        let cloudflare = entries.iter().find(|e| e.id == "cloudflare").unwrap();
        assert!(detail_height(cloudflare, "в истории: отвечал 2/2", &effective_limit(cloudflare), "пинг", true) >= 208);
    }

    #[test]
    fn chart_and_incidents_from_history() {
        // Новейшая запись первой, как в файле истории.
        let history = vec![
            ("23.12.2026 12:00".into(), "работают 4 · хосты отвечают 1/2 · среднее время TCP 90 мс · GLM · Zhipu 90 мс, Groq ✗ (таймаут)".into()),
            ("23.12.2026 11:00".into(), "работают 4 · хосты отвечают 0/8 · среднее время TCP — · GLM · Zhipu ✗ (DNS не ответил), Groq ✗ (DNS не ответил)".into()),
            ("23.12.2026 10:00".into(), "работают 4 · хосты отвечают 1/2 · среднее время TCP 40 мс · GLM · Zhipu 40 мс, Groq ✗".into()),
            ("23.12.2026 09:00".into(), "работают 4 · хосты отвечают 2/2 · среднее время TCP 50 мс · GLM · Zhipu 60 мс, Groq 40 мс".into()),
        ];
        let (commands, label) = chart_for("GLM · Zhipu", &history);
        assert!(commands.starts_with('M') && commands.contains('L'), "{commands}");
        assert!(label.contains("мин 40") && label.contains("макс 90"), "{label}");
        let (empty_commands, empty_label) = chart_for("Groq", &history[..1]);
        assert!(empty_commands.is_empty() && empty_label.contains("успешных замеров нет"));
        let list = incidents(&initial_entries(), &history, "");
        // Сеть в 11:00 — один инцидент, а не падения GLM и Groq;
        // Groq не отвечает с 10:00 и по последней проверке.
        assert!(list.iter().any(|i| i.title == "Без ответов с устройства" && !i.ongoing));
        let groq = list.iter().find(|i| i.title == "Groq").unwrap();
        assert!(groq.ongoing && groq.detail.contains("10:00"), "{}", groq.detail);
        assert!(!list.iter().any(|i| i.title == "GLM · Zhipu"));
        // Фоновая проверка: пара падение/восстановление из лога.
        let log = "23.12.2026 07:00\tGLM · Zhipu\t0\n23.12.2026 08:30\tGLM · Zhipu\t1\n";
        let with_monitor = incidents(&initial_entries(), &history, log);
        let glm = with_monitor.iter().find(|i| i.title == "GLM · Zhipu").unwrap();
        assert!(glm.detail.contains("фоновая проверка") && glm.detail.contains("1 ч 30 мин"), "{}", glm.detail);
        assert_eq!(parse_when("23.12.2026 12:00").unwrap() - parse_when("23.12.2026 09:30").unwrap(), 150);
        assert_eq!(short_cause("✗ таймаут — сеть слабая"), "таймаут");
    }
    #[test]
    fn heatmap_networks_and_incident_stats() {
        let history = vec![
            ("23.12.2026 21:00".into(), "сеть: мобильная · работают 4 · хосты отвечают 0/8 · среднее время TCP — · GLM · Zhipu ✗ (DNS не ответил), Groq ✗ (DNS не ответил)".into()),
            ("23.12.2026 09:00".into(), "сеть: Wi-Fi · работают 4 · хосты отвечают 8/8 · среднее время TCP 50 мс · GLM · Zhipu 40 мс, Groq 60 мс".into()),
            ("22.12.2026 09:30".into(), "работают 4 · хосты отвечают 7/8 · среднее время TCP 80 мс · GLM · Zhipu 80 мс, Groq ✗ (таймаут)".into()),
        ];
        let (cells, line) = heatmap(&history);
        assert_eq!(cells.len(), 24);
        assert_eq!(cells[9].level, 3);
        assert_eq!(cells[21].level, 1);
        assert_eq!(cells[3].level, 0);
        assert!(line.contains("09:00") && line.contains("21:00"), "{line}");
        let nets = network_stats_line(&history);
        assert!(nets.contains("Wi-Fi: проверок 1 · отвечали 100%"), "{nets}");
        assert!(nets.contains("мобильная: проверок 1 · отвечали 0%"), "{nets}");
        assert!(nets.contains("не записана"), "{nets}");
        assert_eq!(summary_network(&history[0].1), "мобильная");
        assert_eq!(network_label(5), "VPN поверх мобильной");
        let export = copy_history_text(&initial_entries(), &history, "");
        assert!(export.contains("история проверок") && export.contains("Сравнение сетей"));
        // Журнал: сеть в 21:00 — инцидент сети, Groq закрыт восстановлением? нет:
        // записи идут новейшей первой, переходы считаются от старых к новым.
        let list = incidents(&initial_entries(), &history, "");
        let stats = incidents_stats_line(&list, history.len());
        assert!(stats.contains("инцидентов"), "{stats}");
    }
    #[test]
    fn snapshot_limit_is_optional_and_validated() {
        let snapshot = include_bytes!("../status-snapshot.json");
        let mut doc: serde_json::Value = serde_json::from_slice(snapshot).unwrap();
        doc["items"][1]["limit"] = serde_json::json!("Пример примечания");
        assert!(parse_feed(&serde_json::to_vec(&doc).unwrap()).is_some());
        doc["items"][1]["limit"] = serde_json::json!("x".repeat(300));
        assert!(parse_feed(&serde_json::to_vec(&doc).unwrap()).is_none());
        let cloudflare = initial_entries().into_iter().find(|e| e.id == "cloudflare").unwrap();
        assert_eq!(effective_limit(&cloudflare), "Нет данных о лимите.");
        assert!(limits_line().contains("неизвестны"));
    }
    #[test]
    fn offline_ui_check_history_and_reopen() {
        use slint::platform::{
            self,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel},
            WindowAdapter,
        };
        struct Headless(Rc<MinimalSoftwareWindow>);
        impl platform::Platform for Headless {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "orbit-ui-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fn local(hosts: Hosts, tx: Sender<Msg>) {
            for (idx, _) in hosts {
                tx.send(Msg::Ping {
                    idx,
                    text: "Тестовый ответ".into(),
                    ok: true,
                    ms: Some(12),
                })
                .unwrap();
            }
            tx.send(Msg::Done).unwrap();
        }
        fn single_fails(hosts: Hosts, tx: Sender<Msg>) {
            assert_eq!(hosts.len(), 1);
            tx.send(Msg::Ping { idx: hosts[0].0, text: "нет ответа".into(), ok: false, ms: None }).unwrap();
            tx.send(Msg::Done).unwrap();
        }
        let (ui, poll) = make_ui_with_checks(local, single_fails, Ok(dir.clone()));
        assert_eq!(ui.get_items().row_count(), 11);
        assert!(ui.get_recommendation().contains("Оценок из источника пока нет"));
        ui.invoke_toggle_filter();
        assert_eq!(ui.get_items().row_count(), 0, "unknown is not a positive observation");
        assert_eq!((ui.get_hero_value(), ui.get_hero_total()), (8, 11));
        ui.invoke_toggle_filter();
        assert_eq!(ui.get_items().row_count(), 11);
        assert_eq!(ui.get_history().row_count(), 0);
        assert!(!poll.running());
        // With no explicit owner endpoints, not even a manual tap starts an update.
        if option_env!("ORBIT_MANIFEST_URL").is_none() || option_env!("ORBIT_APK_URL").is_none() {
            assert!(configured_channel().is_none());
            assert!(!ui.get_update_enabled());
            ui.invoke_check_update();
            assert!(!ui.get_updating());
            assert!(check_update().is_err()); // exits before HTTP
        }
        ui.show().unwrap();
        window.set_size(slint::PhysicalSize::new(400, 800));
        ui.window().request_redraw();
        let mut pixels = vec![Rgb565Pixel::default(); 400 * 800];
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 400);
        }));
        assert!(pixels.iter().any(|p| p != &pixels[0]));
        window.set_size(slint::PhysicalSize::new(800, 360));
        ui.window().request_redraw();
        let mut landscape = vec![Rgb565Pixel::default(); 800 * 360];
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut landscape, 800);
        }));
        assert!(landscape.iter().any(|p| p != &landscape[0]));
        window.set_size(slint::PhysicalSize::new(400, 800));
        ui.invoke_check_all();
        ui.invoke_check_all();
        assert!(ui.get_checking());
        assert!(poll.running());
        let start = Instant::now();
        while ui.get_checking() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15));
            platform::update_timers_and_animations();
        }
        assert!(!ui.get_checking());
        assert_eq!(ui.get_history().row_count(), 1);
        assert!(ui
            .get_history()
            .row_data(0)
            .unwrap()
            .summary
            .contains("8/8"));
        assert!(ui
            .get_history()
            .row_data(0)
            .unwrap()
            .summary
            .contains("GLM · Zhipu 12 мс"));
        assert_eq!(ui.get_progress(), 1.0);
        assert_eq!(ui.get_measured(), 8);
        assert_eq!(ui.get_reached(), 8);
        let receipt = ui.get_history().row_data(0).unwrap();
        assert_eq!((receipt.hits, receipt.probes), (8, 8));
        ui.invoke_check_one(2);
        assert!(ui.get_checking());
        assert_eq!((ui.get_measured(), ui.get_hero_total()), (0, 1));
        let start = Instant::now();
        while ui.get_checking() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15));
            platform::update_timers_and_animations();
        }
        assert!(!ui.get_checking());
        assert_eq!((ui.get_measured(), ui.get_hero_value(), ui.get_hero_total()), (1, 0, 1));
        assert!(ui.get_recommendation().contains("Groq: хост не ответил"));
        assert_eq!(ui.get_history().row_count(), 1, "single check must not write a full receipt");
        #[cfg(not(target_os = "android"))]
        TEST_WIDGET_RECORDS.with(|rows| {
            let rows = rows.borrow();
            assert_eq!(rows.len(), 1, "a single card must not replace the full widget sample");
            let (summary, ok, total) = &rows[0];
            assert_eq!((*ok, *total), (3, 3));
            assert_eq!(summary.as_str(), "GLM ✓ · Groq ✓ · Cloudflare ✓");
        });
        ui.set_tab(1);
        assert_eq!(ui.get_tab(), 1);
        ui.hide().unwrap();
        drop(ui);
        drop(poll);
        let (reopened, _) = make_ui(local, Ok(dir.clone()));
        assert_eq!(reopened.get_history().row_count(), 1);
        assert!(reopened.get_history_error().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Skia внутри Slint собрана более новым libc++, чем в NDK r27, и тянет
/// символ std::__ndk1::__hash_memory, которого нет в libc++_shared из NDK r27:
/// без него UnsatisfiedLinkError до android_main. Свой детерминированный хэш
/// под тем же именем (проверено на устройстве в Shtab 1.0.1+).
#[cfg(target_os = "android")]
#[export_name = "_ZNSt6__ndk113__hash_memoryEPKvm"]
pub extern "C" fn hash_memory_shim(ptr: *const u8, len: usize) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    if !ptr.is_null() {
        for i in 0..len {
            hash ^= unsafe { *ptr.add(i) } as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    hash as usize
}
