use slint::{Image, ModelRc, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

slint::include_modules!();

/// URL JSON-статусов, которые публикует Скиф (Google Drive Максима).
/// Пока пусто: приложение честно показывает снимок от 22.12.2026 и живые
/// пинги с телефона. Следующим шагом сюда вшивается адрес манифеста,
/// как канал обновлений «Свечи». Ключей моделей в приложении нет и не будет.
const STATUS_URL: &str = "";
const SNAPSHOT_DATE: &str = "22.12.2026";

/// Канал обновлений в Google Drive Максима (как у «Свечи»):
/// shtab.apk и shtab-update.json с доступом по ссылке, Скиф заменяет
/// содержимое тех же файлов, приложение обновляется кнопкой.
const VERSION_CODE: i64 = 4;
const VERSION_NAME: &str = "1.1.0";
const UPDATE_MANIFEST_URL: &str =
    "https://drive.usercontent.google.com/download?id=1GUMl6Zyo5IwUDhkYTyNnkro0SVxTPM5z&export=download&confirm=t";

// ---------------------------------------------------------------- icons
// Самописные пиксельные иконки 12x12, как в «Свече»/«Туши».
const ICON_STAR: &[&str] = &[
    ".....##.....", ".....##.....", "....####....", ".##########.", "..########..",
    "...######...", "...######...", "..###..###..", "..##....##..", ".##......##.",
    "............", "............",
];
const ICON_CHAT: &[&str] = &[
    ".##########.", "#..........#", "#..##..##..#", "#..........#", "#..######..#",
    "#..........#", ".##########.", "....##......", "...##.......", "..##........",
    "............", "............",
];
const ICON_BOLT: &[&str] = &[
    "......####..", ".....####...", "....####....", "...#########", "..########..",
    ".....####...", "....####....", "...####.....", "..####......", ".####.......",
    "####........", "............",
];
const ICON_CLOUD: &[&str] = &[
    "....####....", "..########..", ".##########.", "############", "############",
    ".##########.", "............", "..##..##....", "............", "..##..##....",
    "............", "............",
];
const ICON_CHIP: &[&str] = &[
    "..#..#..#...", ".##########.", ".#........#.", ".#..####..#.", "#...#..#...#",
    "#...####...#", ".#........#.", ".#........#.", ".##########.", "..#..#..#...",
    "............", "............",
];
const ICON_G: &[&str] = &[
    "...######...", "..##....##..", ".##.........", ".##.........", ".##...####..",
    ".##.....##..", "..##....##..", "...######...", "............", "....##..##..",
    "............", "............",
];
const ICON_ROUTE: &[&str] = &[
    ".##.........", "####........", ".##.........", "..#.........", "..####......",
    ".....#......", ".....####...", "........#...", "........####", ".........##.",
    "............", "............",
];
const ICON_WAVE: &[&str] = &[
    "............", "..##....##..", ".####..####.", "##..####..##", "#....##....#",
    "............", "..##....##..", ".####..####.", "##..####..##", "#....##....#",
    "............", "............",
];
const ICON_EYE: &[&str] = &[
    "....####....", "..##....##..", ".##..##..##.", "#...####...#", ".##..##..##.",
    "..##....##..", "....####....", "............", "............", "............",
    "............", "............",
];
const ICON_MOON: &[&str] = &[
    "......####..", "....##....#.", "...##.......", "..##........", "..##........",
    "..##........", "...##.......", "....##....#.", "......####..", "............",
    "............", "............",
];
const ICON_CODE: &[&str] = &[
    "....#....#..", "...##....##.", "..##......##", ".##........#", "..##......##",
    "...##....##.", "....#....#..", "............", "............", "............",
    "............", "............",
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
                    px[i] = slint::Rgba8Pixel { r: v, g: v, b: v, a: 255 };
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
            Some(h) => format!("пинг: ещё не проверяли · {h}"),
            None => "пинг: —".into(),
        },
        ping_state: 0,
        ping_ms: None,
    };
    vec![
        mk("skif", "Скиф", "Muse Spark", "работает",
           "основной агент; вторые модели ниже зовёт он сам",
           "лимиты — по твоему тарифу Muse", None, 0, ICON_STAR),
        mk("glm", "GLM · Zhipu", "glm-4.5-flash", "работает",
           "бесплатная вторая; glm-4.7-flash бывает перегружена (429)",
           "бесплатный тариф Zhipu", Some("open.bigmodel.cn"), 0, ICON_CHAT),
        mk("groq", "Groq", "openai/gpt-oss-120b", "работает",
           "самая быстрая из вторых, отвечает примерно за секунду",
           "бесплатный тариф Groq", Some("api.groq.com"), 0, ICON_BOLT),
        mk("cloudflare", "Cloudflare Workers AI", "@cf/meta/llama-3.1-8b-instruct", "работает",
           "запасная вторая модель на Workers AI",
           "10 000 нейронов/день бесплатно", Some("api.cloudflare.com"), 0, ICON_CLOUD),
        mk("sambanova", "SambaNova", "модели по списку API", "ждёт карту",
           "ключ валиден, но инференс отвечает 402 — карту не привязываем",
           "без способа оплаты не обслуживает", Some("api.sambanova.ai"), 1, ICON_CHIP),
        mk("gigachat", "GigaChat", "GigaChat API", "недоступен с VM",
           "ключ сохранён; серверы Сбера не отвечают Скифу, похоже на геоблок",
           "бесплатный пакет для физлиц", Some("api.giga.chat"), 2, ICON_G),
        mk("openrouter", "OpenRouter", "—", "не пустил из РФ",
           "сайт из РФ не открылся, ключ не вводил",
           "—", Some("openrouter.ai"), 2, ICON_ROUTE),
        mk("cohere", "Cohere", "—", "нет регистрации",
           "анкета dashboard не отправлялась из РФ, ключ не вводил",
           "—", Some("api.cohere.com"), 2, ICON_WAVE),
        mk("nvidia", "NVIDIA NIM", "—", "отложена",
           "нужна привязка номера телефона — ты отложил",
           "—", Some("integrate.api.nvidia.com"), 3, ICON_EYE),
        mk("deepseek", "DeepSeek", "DeepSeek Flash", "не подключаем",
           "ты решил не подключать: хотел совместить со Скифом, а не вторую модель",
           "—", None, 3, ICON_MOON),
        mk("codex", "Codex", "через ChatGPT", "не подключаем",
           "ты решил пока не подключать",
           "—", None, 3, ICON_CODE),
    ]
}

fn summary_line(entries: &[Entry]) -> String {
    let count = |s: i32| entries.iter().filter(|e| e.state == s).count();
    format!(
        "работают {} · с нюансами {} · недоступны {} · выключены {}",
        count(0),
        count(1),
        count(2),
        count(3)
    )
}

// ---------------------------------------------------------------- history
static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn history_path() -> PathBuf {
    let dir = DATA_DIR.get().cloned().unwrap_or_else(|| {
        std::env::var_os("SHTAB_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".shtab"))
    });
    let _ = std::fs::create_dir_all(&dir);
    dir.join("history.tsv")
}

fn load_history() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(history_path()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .take(50)
        .collect()
}

fn save_history(history: &[(String, String)]) {
    let mut out = String::new();
    for (when, summary) in history.iter().take(50) {
        out.push_str(&format!(
            "{}\t{}\n",
            when.replace(['\t', '\n'], " "),
            summary.replace(['\t', '\n'], " ")
        ));
    }
    if let Ok(mut f) = std::fs::File::create(history_path()) {
        let _ = f.write_all(out.as_bytes());
    }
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
    Ping { idx: usize, text: String, ok: bool, ms: Option<u128> },
    Status { id: String, status: String, detail: String, state: i32 },
    Updated(String),
    Done,
    UpdateStatus(String),
    UpdateReady(String),
}

fn ping_host(host: &str) -> (String, bool, Option<u128>) {
    let started = Instant::now();
    let addrs: Vec<_> = match (host, 443).to_socket_addrs() {
        Ok(it) => it.collect(),
        Err(_) => return (format!("пинг: имя не разрешилось · {host}"), false, None),
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, Duration::from_secs(4)).is_ok() {
            let ms = started.elapsed().as_millis();
            return (format!("пинг: {ms} мс · {host} отвечает"), true, Some(ms));
        }
    }
    (format!("пинг: нет ответа · {host}:443"), false, None)
}

/// Статусы от Скифа из JSON (когда STATUS_URL будет вшит).
fn fetch_statuses(tx: &Sender<Msg>) {
    if STATUS_URL.is_empty() {
        return;
    }
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build();
    let Ok(resp) = agent.get(STATUS_URL).call() else { return };
    let Ok(text) = resp.into_string() else { return };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    if let Some(updated) = value["updated"].as_str() {
        let _ = tx.send(Msg::Updated(format!(
            "Статусы от Скифа обновлены: {updated}. Пинги на карточках — живые, с твоего телефона, без ключей."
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

/// Проверка и скачивание обновления из канала Drive.
fn check_update(tx: &Sender<Msg>) {
    let send = |text: &str| {
        let _ = tx.send(Msg::UpdateStatus(text.into()));
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build();
    send("проверяю канал обновлений…");
    let manifest = agent
        .get(UPDATE_MANIFEST_URL)
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    let Some(manifest) = manifest else {
        send("не удалось проверить обновление");
        return;
    };
    let code = manifest["versionCode"].as_i64().unwrap_or(0);
    let name = manifest["versionName"].as_str().unwrap_or("?");
    if code <= VERSION_CODE {
        send(&format!("у тебя последняя версия {VERSION_NAME}"));
        return;
    }
    let Some(url) = manifest["apkUrl"].as_str() else {
        send("в манифесте нет ссылки на APK");
        return;
    };
    send(&format!("скачиваю версию {name}…"));
    let dir = DATA_DIR.get().cloned().unwrap_or_else(|| PathBuf::from(".shtab"));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("shtab-update.apk");
    let downloaded = (|| -> Option<u64> {
        let resp = agent.get(url).call().ok()?;
        let mut reader = resp.into_reader();
        let mut file = std::fs::File::create(&path).ok()?;
        let n = std::io::copy(&mut reader, &mut file).ok()?;
        file.flush().ok()?;
        Some(n)
    })();
    match downloaded {
        Some(n) if n > 1_000_000 => {
            // APK — это zip, проверяем сигнатуру PK
            let head = std::fs::read(&path).unwrap_or_default();
            if head.starts_with(b"PK") {
                send(&format!("версия {name} скачана, открываю установщик…"));
                let _ = tx.send(Msg::UpdateReady(path.to_string_lossy().into_owned()));
            } else {
                send("скачанный файл не похож на APK");
            }
        }
        _ => send("не удалось скачать обновление"),
    }
}

// ---------------------------------------------------------------- ui glue
fn refresh_items(ui: &AppWindow, entries: &[Entry]) {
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
            icon: pixel_icon(e.icon, e.state == 3),
        })
        .collect();
    ui.set_items(ModelRc::new(Rc::new(VecModel::from(items))));
    ui.set_summary(summary_line(entries).into());
}

fn refresh_history(ui: &AppWindow, history: &[(String, String)]) {
    let items: Vec<HistoryItem> = history
        .iter()
        .map(|(when, summary)| HistoryItem {
            when: when.clone().into(),
            summary: summary.clone().into(),
        })
        .collect();
    ui.set_history(ModelRc::new(Rc::new(VecModel::from(items))));
}

pub fn run() {
    let ui = AppWindow::new().expect("create window");
    let entries = Rc::new(RefCell::new(initial_entries()));
    let history = Rc::new(RefCell::new(load_history()));
    let rx: Rc<RefCell<Option<Receiver<Msg>>>> = Rc::new(RefCell::new(None));
    let rx_update: Rc<RefCell<Option<Receiver<Msg>>>> = Rc::new(RefCell::new(None));
    let total = Rc::new(Cell::new(0usize));
    let done = Rc::new(Cell::new(0usize));

    refresh_items(&ui, &entries.borrow());
    refresh_history(&ui, &history.borrow());
    ui.set_updated(
        format!(
            "Статусы от Скифа — снимок {SNAPSHOT_DATE}, проверено при подключении. \
             Пинги на карточках — живые, с твоего телефона, ключи для них не нужны. \
             Автопубликацию статусов от Скифа подключим следующим шагом через твой Google Drive."
        )
        .into(),
    );

    // Опрос канала результатов в UI-потоке.
    let poll = Timer::default();
    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let history = history.clone();
        let rx = rx.clone();
        let rx_update = rx_update.clone();
        let total = total.clone();
        let done = done.clone();
        poll.start(TimerMode::Repeated, Duration::from_millis(120), move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let mut finished = false;
            {
                let guard = rx_update.borrow();
                if let Some(receiver) = guard.as_ref() {
                    while let Ok(msg) = receiver.try_recv() {
                        match msg {
                            Msg::UpdateStatus(text) => {
                                let busy = text.contains('…');
                                ui.set_update_status(text.into());
                                if !busy {
                                    ui.set_updating(false);
                                }
                            }
                            Msg::UpdateReady(path) => {
                                ui.set_updating(false);
                                install_update(&path);
                            }
                            _ => {}
                        }
                    }
                }
            }
            {
                let guard = rx.borrow();
                let Some(receiver) = guard.as_ref() else { return };
                while let Ok(msg) = receiver.try_recv() {
                    match msg {
                        Msg::Ping { idx, text, ok, ms } => {
                            let mut list = entries.borrow_mut();
                            if let Some(e) = list.get_mut(idx) {
                                e.ping = text;
                                e.ping_state = if ok { 1 } else { 2 };
                                e.ping_ms = ms;
                            }
                            done.set(done.get() + 1);
                        }
                        Msg::Status { id, status, detail, state } => {
                            let mut list = entries.borrow_mut();
                            if let Some(e) = list.iter_mut().find(|e| e.id == id) {
                                e.status = status;
                                if !detail.is_empty() {
                                    e.detail = detail;
                                }
                                e.state = state;
                            }
                        }
                        Msg::Updated(text) => ui.set_updated(text.into()),
                        Msg::Done => finished = true,
                        Msg::UpdateStatus(_) | Msg::UpdateReady(_) => {}
                    }
                }
            }
            if total.get() > 0 {
                ui.set_progress(done.get() as f32 / total.get() as f32);
            }
            refresh_items(&ui, &entries.borrow());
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
                    "{} · хосты отвечают {}/{} · средний пинг {}",
                    summary_line(&list),
                    reachable,
                    pinged,
                    avg
                );
                drop(list);
                let mut hist = history.borrow_mut();
                hist.insert(0, (now_chita(), summary));
                hist.truncate(50);
                save_history(&hist);
                refresh_history(&ui, &hist);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let entries = entries.clone();
        let rx = rx.clone();
        let rx_update = rx_update.clone();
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
            std::thread::spawn(move || {
                fetch_statuses(&tx);
                let mut handles = Vec::new();
                for (idx, host) in hosts {
                    let tx = tx.clone();
                    handles.push(std::thread::spawn(move || {
                        let (text, ok, ms) = ping_host(host);
                        let _ = tx.send(Msg::Ping { idx, text, ok, ms });
                    }));
                }
                for h in handles {
                    let _ = h.join();
                }
                let _ = tx.send(Msg::Done);
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let rx_update = rx_update.clone();
        ui.on_check_update(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            if ui.get_updating() {
                return;
            }
            ui.set_updating(true);
            ui.set_update_status("проверяю…".into());
            let (tx, receiver) = channel::<Msg>();
            *rx_update.borrow_mut() = Some(receiver);
            std::thread::spawn(move || check_update(&tx));
        });
    }

    ui.run().expect("run ui");
    drop(poll);
}

/// Указатели JavaVM и Activity для JNI-вызова установщика обновлений.
#[cfg(target_os = "android")]
static ANDROID_VM_ACTIVITY: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();

/// Передать скачанный APK Java-установщику (com.maxim.shtab.Updater).
#[cfg(target_os = "android")]
fn install_update(path: &str) {
    use jni::objects::{JObject, JValue};
    let Some(&(vm_ptr, activity_ptr)) = ANDROID_VM_ACTIVITY.get() else {
        android_log("install_update: no vm/activity");
        return;
    };
    let vm = unsafe { jni::JavaVM::from_raw(vm_ptr as *mut jni::sys::JavaVM) };
    let result: Result<(), Box<dyn std::error::Error>> = vm.attach_current_thread(|env| {
        let activity =
            unsafe { JObject::from_raw(env, activity_ptr as jni::sys::jobject) };
        let updater_class = env.load_class(jni::jni_str!("com.maxim.shtab.Updater"))?;
        let path_string = env.new_string(path)?;
        env.call_static_method(
            &updater_class,
            jni::jni_str!("install"),
            jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)V"),
            &[JValue::Object(&activity), JValue::Object(&path_string)],
        )?;
        Ok(())
    });
    match result {
        Ok(()) => android_log("install_update: handed to Java updater"),
        Err(e) => android_log(&format!("install_update failed: {e}")),
    }
}

#[cfg(not(target_os = "android"))]
fn install_update(_path: &str) {}

/// Skia внутри Slint собрана более новым libc++, чем в NDK r27, и тянет
/// символ std::__ndk1::__hash_memory, которого нет ни в системе, ни в
/// libc++_shared из NDK: приложение падало с UnsatisfiedLinkError ещё до
/// android_main. Даём свой детерминированный хэш под тем же именем —
/// для unordered_map внутри Skia важна только согласованность в процессе.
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
    // splitmix64 finalizer, чтобы младшие биты тоже перемешивались
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    hash as usize
}

#[cfg(target_os = "android")]
fn android_log(msg: &str) {
    use std::ffi::CString;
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
    let _ = ANDROID_VM_ACTIVITY.set((app.vm_as_ptr() as usize, app.activity_as_ptr() as usize));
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
            android_log(&format!("slint init failed: {e:?}"));
            return;
        }
    }
    run();
    android_log("run: finished");
}
