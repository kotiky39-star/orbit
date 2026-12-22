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

const STATUS_URL: Option<&str> = option_env!("ORBIT_STATUS_URL");
const SNAPSHOT_DATE: &str = "22.12.2026";
const VERSION_CODE: i64 = include!(concat!(env!("OUT_DIR"), "/orbit_version_code.rs"));
const VERSION_NAME: &str = env!("CARGO_PKG_VERSION");
const UPDATE_MANIFEST_URL: Option<&str> = option_env!("ORBIT_MANIFEST_URL");
const UPDATE_APK_URL: Option<&str> = option_env!("ORBIT_APK_URL");

// ---------------------------------------------------------------- icons
// Самописные пиксельные иконки 12x12, как в «Свече»/«Туши».
const ICON_STAR: &[&str] = &[
    ".....##.....",
    ".....##.....",
    "....####....",
    ".##########.",
    "..########..",
    "...######...",
    "...######...",
    "..###..###..",
    "..##....##..",
    ".##......##.",
    "............",
    "............",
];
const ICON_CHAT: &[&str] = &[
    ".##########.",
    "#..........#",
    "#..##..##..#",
    "#..........#",
    "#..######..#",
    "#..........#",
    ".##########.",
    "....##......",
    "...##.......",
    "..##........",
    "............",
    "............",
];
const ICON_BOLT: &[&str] = &[
    "......####..",
    ".....####...",
    "....####....",
    "...#########",
    "..########..",
    ".....####...",
    "....####....",
    "...####.....",
    "..####......",
    ".####.......",
    "####........",
    "............",
];
const ICON_CLOUD: &[&str] = &[
    "....####....",
    "..########..",
    ".##########.",
    "############",
    "############",
    ".##########.",
    "............",
    "..##..##....",
    "............",
    "..##..##....",
    "............",
    "............",
];
const ICON_CHIP: &[&str] = &[
    "..#..#..#...",
    ".##########.",
    ".#........#.",
    ".#..####..#.",
    "#...#..#...#",
    "#...####...#",
    ".#........#.",
    ".#........#.",
    ".##########.",
    "..#..#..#...",
    "............",
    "............",
];
const ICON_G: &[&str] = &[
    "...######...",
    "..##....##..",
    ".##.........",
    ".##.........",
    ".##...####..",
    ".##.....##..",
    "..##....##..",
    "...######...",
    "............",
    "....##..##..",
    "............",
    "............",
];
const ICON_ROUTE: &[&str] = &[
    ".##.........",
    "####........",
    ".##.........",
    "..#.........",
    "..####......",
    ".....#......",
    ".....####...",
    "........#...",
    "........####",
    ".........##.",
    "............",
    "............",
];
const ICON_WAVE: &[&str] = &[
    "............",
    "..##....##..",
    ".####..####.",
    "##..####..##",
    "#....##....#",
    "............",
    "..##....##..",
    ".####..####.",
    "##..####..##",
    "#....##....#",
    "............",
    "............",
];
const ICON_EYE: &[&str] = &[
    "....####....",
    "..##....##..",
    ".##..##..##.",
    "#...####...#",
    ".##..##..##.",
    "..##....##..",
    "....####....",
    "............",
    "............",
    "............",
    "............",
    "............",
];
const ICON_MOON: &[&str] = &[
    "......####..",
    "....##....#.",
    "...##.......",
    "..##........",
    "..##........",
    "..##........",
    "...##.......",
    "....##....#.",
    "......####..",
    "............",
    "............",
    "............",
];
const ICON_CODE: &[&str] = &[
    "....#....#..",
    "...##....##.",
    "..##......##",
    ".##........#",
    "..##......##",
    "...##....##.",
    "....#....#..",
    "............",
    "............",
    "............",
    "............",
    "............",
];

fn pixel_icon(map: &[&str], dim: bool) -> Image {
    let scale = 3u32;
    let (w, h) = (12 * scale, 12 * scale);
    let mut buf = SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let px = buf.make_mut_slice();
    let v: u8 = if dim { 0x8a } else { 0xf5 };
    for (y, row) in map.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            if ch != '#' {
                continue;
            }
            for dy in 0..scale {
                for dx in 0..scale {
                    let i = ((y as u32 * scale + dy) * w + (x as u32 * scale + dx)) as usize;
                    px[i] = slint::Rgba8Pixel {
                        r: v,
                        g: v,
                        b: v,
                        a: 255,
                    };
                }
            }
        }
    }
    Image::from_rgba8(buf)
}

// ---------------------------------------------------------------- data
#[derive(Clone)]
struct Entry {
    id: &'static str,
    name: &'static str,
    model: String,
    status: String,
    detail: String,
    limit: &'static str,
    host: Option<&'static str>,
    state: i32, // 0 ok, 1 warn, 2 bad, 3 off
    icon: &'static [&'static str],
    ping: String,
    ping_state: i32, // 0 unknown, 1 ok, 2 fail
    ping_ms: Option<u128>,
}

fn initial_entries() -> Vec<Entry> {
    let mk = |id, name, model: &str, status: &str, detail: &str, limit, host, state, icon| Entry {
        id,
        name,
        model: model.into(),
        status: status.into(),
        detail: detail.into(),
        limit,
        host,
        state,
        icon,
        ping: match host {
            Some(h) => format!("TCP: ещё не проверяли · {h}"),
            None => "пинг: —".into(),
        },
        ping_state: 0,
        ping_ms: None,
    };
    vec![
        mk(
            "skif",
            "Скиф",
            "Muse Spark",
            "работает",
            "основной агент; вторые модели ниже зовёт он сам",
            "лимиты — по твоему тарифу Muse",
            None,
            0,
            ICON_STAR,
        ),
        mk(
            "glm",
            "GLM · Zhipu",
            "glm-4.5-flash",
            "работает",
            "бесплатная вторая; glm-4.7-flash бывает перегружена (429)",
            "бесплатный тариф Zhipu",
            Some("open.bigmodel.cn"),
            0,
            ICON_CHAT,
        ),
        mk(
            "groq",
            "Groq",
            "openai/gpt-oss-120b",
            "работает",
            "самая быстрая из вторых, отвечает примерно за секунду",
            "бесплатный тариф Groq",
            Some("api.groq.com"),
            0,
            ICON_BOLT,
        ),
        mk(
            "cloudflare",
            "Cloudflare Workers AI",
            "@cf/meta/llama-3.1-8b-instruct",
            "работает",
            "запасная вторая модель на Workers AI",
            "10 000 нейронов/день бесплатно",
            Some("api.cloudflare.com"),
            0,
            ICON_CLOUD,
        ),
        mk(
            "sambanova",
            "SambaNova",
            "модели по списку API",
            "ждёт карту",
            "ключ валиден, но инференс отвечает 402 — карту не привязываем",
            "без способа оплаты не обслуживает",
            Some("api.sambanova.ai"),
            1,
            ICON_CHIP,
        ),
        mk(
            "gigachat",
            "GigaChat",
            "GigaChat API",
            "недоступен с VM",
            "ключ сохранён; серверы Сбера не отвечают Скифу, похоже на геоблок",
            "бесплатный пакет для физлиц",
            Some("api.giga.chat"),
            2,
            ICON_G,
        ),
        mk(
            "openrouter",
            "OpenRouter",
            "—",
            "не пустил из РФ",
            "сайт из РФ не открылся, ключ не вводил",
            "—",
            Some("openrouter.ai"),
            2,
            ICON_ROUTE,
        ),
        mk(
            "cohere",
            "Cohere",
            "—",
            "нет регистрации",
            "анкета dashboard не отправлялась из РФ, ключ не вводил",
            "—",
            Some("api.cohere.com"),
            2,
            ICON_WAVE,
        ),
        mk(
            "nvidia",
            "NVIDIA NIM",
            "—",
            "отложена",
            "нужна привязка номера телефона — ты отложил",
            "—",
            Some("integrate.api.nvidia.com"),
            3,
            ICON_EYE,
        ),
        mk(
            "deepseek",
            "DeepSeek",
            "DeepSeek Flash",
            "не подключаем",
            "ты решил не подключать: хотел совместить со Скифом, а не вторую модель",
            "—",
            None,
            3,
            ICON_MOON,
        ),
        mk(
            "codex",
            "Codex",
            "через ChatGPT",
            "не подключаем",
            "ты решил пока не подключать",
            "—",
            None,
            3,
            ICON_CODE,
        ),
    ]
}

fn summary_line(entries: &[Entry]) -> String {
    let count = |s: i32| entries.iter().filter(|e| e.state == s).count();
    format!(
        "снимок: работают {} · с нюансами {} · недоступны {} · выключены {}",
        count(0),
        count(1),
        count(2),
        count(3)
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
/// Время по Чите (UTC+9), как у Максима дома.
fn now_chita() -> String {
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
    },
    Updated(String),
    Done,
    UpdateStatus(String),
    Offer(channel::Release),
    UpdateReady(String),
}

fn ping_host(host: &str) -> (String, bool, Option<u128>) {
    let started = Instant::now();
    let addrs = match (host, 443).to_socket_addrs() {
        Ok(it) => it,
        Err(_) => return (format!("TCP: DNS не ответил · {host}"), false, None),
    };
    for addr in addrs {
        let remaining = Duration::from_secs(5).saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        if TcpStream::connect_timeout(&addr, remaining.min(Duration::from_secs(2))).is_ok() {
            let ms = started.elapsed().as_millis();
            return (format!("TCP: {ms} мс · {host}:443"), true, Some(ms));
        }
    }
    (format!("TCP: нет соединения · {host}:443"), false, None)
}

/// One in-flight resolver per known host, including across slow/timed-out requests.
/// Late workers write only to their own generation's private receiver.
type Hosts = Vec<(usize, &'static str)>;
type Probe = fn(&str) -> (String, bool, Option<u128>);
fn check_hosts(hosts: Hosts, tx: &Sender<Msg>) {
    check_hosts_with(hosts, tx, Duration::from_secs(7), ping_host)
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
/// Статусы от Скифа из JSON (когда STATUS_URL будет вшит).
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
            || !i["state"].as_i64().is_some_and(|n| (0..=3).contains(&n))
            || !i["detail"]
                .as_str()
                .is_some_and(|t| t.chars().count() <= 512)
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
        let _=tx.send(Msg::Updated("Обновить снимок не удалось. Показаны последние загруженные статусы; TCP проверяется отдельно.".into()));
        return;
    };
    if let Some(updated) = value["updated"].as_str() {
        let _ = tx.send(Msg::Updated(format!(
            "Статусы от Скифа обновлены: {updated}. Проверка TCP показывает доступность хоста, но не состояние модели."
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
                });
            }
        }
    }
}

fn configured_channel() -> Option<(url::Url, url::Url)> {
    Some((
        channel::endpoint(UPDATE_MANIFEST_URL?).ok()?,
        channel::endpoint(UPDATE_APK_URL?).ok()?,
    ))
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
        let dir = data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("orbit-update.part");
        let dest = dir.join("shtab-update.apk");
        let body = channel::get(&release.url, 45)?;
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
        .map(|path| Msg::UpdateReady(path.to_string_lossy().into_owned()))
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- ui glue
fn refresh_items(ui: &AppWindow, entries: &[Entry]) {
    ui.set_host_count(entries.iter().filter(|e| e.host.is_some()).count() as i32);
    ui.set_measured(entries.iter().filter(|e| e.ping_state != 0).count() as i32);
    ui.set_reached(entries.iter().filter(|e| e.ping_state == 1).count() as i32);
    let items: Vec<AiItem> = entries
        .iter()
        .map(|e| AiItem {
            name: e.name.into(),
            model: e.model.clone().into(),
            status: e.status.clone().into(),
            detail: e.detail.clone().into(),
            limit: e.limit.into(),
            host: e.host.unwrap_or("").into(),
            ping: e.ping.clone().into(),
            state: e.state,
            ping_state: e.ping_state,
            icon: {
                thread_local! { static ICONS:RefCell<std::collections::HashMap<(&'static str,bool),Image>>=RefCell::new(Default::default()); }
                ICONS.with(|cache|cache.borrow_mut().entry((e.id,e.state==3)).or_insert_with(||pixel_icon(e.icon,e.state==3)).clone())
            },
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
fn refresh_history(ui: &AppWindow, history: &[(String, String)]) {
    let items: Vec<HistoryItem> = history
        .iter()
        .map(|(when, summary)| {
            let (hits, probes, timing) = measurements(summary).unwrap_or((0, 0, ""));
            HistoryItem {
                when: when.clone().into(),
                summary: summary.clone().into(),
                hits,
                probes,
                timing: timing.into(),
            }
        })
        .collect();
    ui.set_history(ModelRc::new(Rc::new(VecModel::from(items))));
}

fn live_check(hosts: Hosts, tx: Sender<Msg>) {
    fetch_statuses(&tx);
    check_hosts(hosts, &tx);
    let _ = tx.send(Msg::Done);
}
fn make_ui(check: fn(Hosts, Sender<Msg>), dir: io::Result<PathBuf>) -> (AppWindow, Rc<Timer>) {
    let ui = AppWindow::new().expect("create window");
    ui.set_app_version(VERSION_NAME.into());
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
    let offer = Rc::new(RefCell::new(None::<channel::Release>));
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

    refresh_items(&ui, &entries.borrow());
    refresh_history(&ui, &history.borrow());
    ui.set_updated(
        format!(
            "Встроенный снимок от {SNAPSHOT_DATE}. Это не текущее состояние аккаунтов. Проверка TCP с телефона показывает только доступность хоста, а не работу модели."
        )
        .into(),
    );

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
        let offer = offer.clone();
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
                        ui.set_updating(false);
                    }
                    Ok(Msg::UpdateStatus(text)) => {
                        ui.set_update_status(text.into());
                        ui.set_updating(false);
                    }
                    Ok(Msg::UpdateReady(path)) => {
                        let status = install_update(&path)
                            .map(|_| "передано установщику Android".to_owned())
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
                        } => {
                            let mut list = entries.borrow_mut();
                            if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                                changed = true;
                                e.status = status;
                                if !detail.is_empty() {
                                    e.detail = detail;
                                }
                                e.state = state;
                            }
                        }
                        Msg::Updated(text) => ui.set_updated(text.into()),
                        Msg::Done => finished = true,
                        Msg::Offer(_) | Msg::UpdateStatus(_) | Msg::UpdateReady(_) => {}
                    }
                }
            }
            if total.get() > 0 {
                ui.set_progress(done.get() as f32 / total.get() as f32);
            }
            if changed {
                refresh_items(&ui, &entries.borrow());
            }
            if interrupted || (finished && done.get() != total.get()) {
                ui.set_checking(false);
                *rx.borrow_mut() = None;
                ui.set_updated(
                    "Проверка прервана. Неполный результат в историю не записан.".into(),
                );
                return;
            }
            if finished {
                ui.set_checking(false);
                ui.set_progress(1.0);
                *rx.borrow_mut() = None;
                let list = entries.borrow();
                let reachable = list.iter().filter(|e| e.ping_state == 1).count();
                let pinged = list.iter().filter(|e| e.host.is_some()).count();
                let ms: Vec<u128> = list.iter().filter_map(|e| e.ping_ms).collect();
                let avg = if ms.is_empty() {
                    "—".to_string()
                } else {
                    format!("{} мс", ms.iter().sum::<u128>() / ms.len() as u128)
                };
                let summary = format!(
                    "{} · хосты отвечают {}/{} · среднее время TCP {}",
                    summary_line(&list),
                    reachable,
                    pinged,
                    avg
                );
                drop(list);
                let mut hist = history.borrow_mut();
                hist.insert(0, (now_chita(), summary));
                hist.truncate(50);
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
                refresh_history(&ui, &hist);
            }
        });
    }
    poll.stop();

    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let rx = rx.clone();
        let poll = poll.clone();
        let total = total.clone();
        let done = done.clone();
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
            refresh_items(&ui, &entries.borrow());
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
                ui.set_checking(false);
                ui.set_updated("Не удалось запустить проверку".into());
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
                        Some(release) => download_update(release),
                        None => check_update(),
                    };
                    let _ = tx.send(result.unwrap_or_else(Msg::UpdateStatus));
                })
                .is_err()
            {
                *rx_update.borrow_mut() = None;
                ui.set_updating(false);
                ui.set_update_status("Не удалось запустить обновление".into());
            }
        });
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
    fn exact_snapshot_and_invalid_feeds() {
        let snapshot = include_bytes!("../status-snapshot.json");
        assert!(parse_feed(snapshot).is_some());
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
        let (ui, poll) = make_ui(local, Ok(dir.clone()));
        assert_eq!(ui.get_items().row_count(), 11);
        assert_eq!(ui.get_history().row_count(), 0);
        assert!(!poll.running());
        if UPDATE_MANIFEST_URL.is_none() {
            ui.invoke_check_update();
            assert!(!ui.get_updating());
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
        assert_eq!(ui.get_progress(), 1.0);
        assert_eq!(ui.get_measured(), 8);
        assert_eq!(ui.get_reached(), 8);
        let receipt = ui.get_history().row_data(0).unwrap();
        assert_eq!((receipt.hits, receipt.probes), (8, 8));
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
