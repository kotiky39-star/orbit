//! No device, network, or fabricated provider result. With ORBIT_RENDER_DIR set,
//! also export the real software-rendered frame for each live UI state.
use super::*;
use slint::{
    platform::{
        self,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        WindowAdapter,
    },
    Model,
};
struct Headless(Rc<MinimalSoftwareWindow>, Rc<Cell<u32>>);
impl platform::Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
    fn set_clipboard_text(&self, _text: &str, _clipboard: platform::Clipboard) {
        self.1.set(self.1.get() + 1);
    }
}
fn settle() {
    for _ in 0..28 { // дольше анимации раскрытия 320ms
        platform::update_timers_and_animations();
        std::thread::sleep(Duration::from_millis(16));
    }
}
fn draw(
    window: &Rc<MinimalSoftwareWindow>,
    u: &AppWindow,
    name: &str,
    width: u32,
    height: u32,
) -> Vec<slint::Rgb8Pixel> {
    window.set_size(slint::PhysicalSize::new(width, height));
    settle();
    u.window().request_redraw();
    let mut px = vec![slint::Rgb8Pixel::default(); (width * height) as usize];
    assert!(window.draw_if_needed(|r| {
        r.render(&mut px, width as usize);
    }));
    if let Some(dir) = std::env::var_os("ORBIT_RENDER_DIR") {
        let mut f =
            std::fs::File::create(std::path::PathBuf::from(dir).join(format!("{name}.ppm")))
                .unwrap();
        write!(f, "P6\n{width} {height}\n255\n").unwrap();
        for p in &px {
            f.write_all(&[p.r, p.g, p.b]).unwrap();
        }
    }
    px
}
fn tap(w: &MinimalSoftwareWindow, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let position = slint::LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    w.dispatch_event(WindowEvent::PointerPressed { position, button });
    w.dispatch_event(WindowEvent::PointerReleased { position, button });
}
#[test]
fn actual_dashboard_details_history_and_info_render() {
    let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let clipboard_writes = Rc::new(Cell::new(0));
    platform::set_platform(Box::new(Headless(w.clone(), clipboard_writes.clone()))).unwrap();
    let (u, _poll) = make_ui(
        live_check,
        Ok(std::env::temp_dir().join(format!("orbit-ui-nonexistent-{}", std::process::id()))),
    );
    u.show().unwrap();
    assert_eq!(u.get_host_count(), 8);
    assert_eq!(u.get_items().row_count(), 11);
    assert_eq!(u.get_measured(), 0);
    assert_eq!(u.get_reached(), 0);
    // График пинга в деталях GLM: синтетические замеры только для рендера.
    let mut items: Vec<AiItem> = (0..u.get_items().row_count())
        .map(|i| u.get_items().row_data(i).unwrap())
        .collect();
    items[1].chart = "M 2.0 20.0 L 26.0 8.0 L 50.0 26.0 M 74.0 12.0 L 98.0 18.0".into();
    items[1].chart_label =
        "пинг, последние 5 проверок: мин 40 · макс 120 мс · последний 84 мс · без ответа: 1 (разрывы линии)".into();
    items[1].detail_h += 96;
    u.set_items(ModelRc::new(Rc::new(VecModel::from(items))));
    let list = draw(&w, &u, "01-services", 400, 800);
    tap(&w, 126., 521.);
    assert_eq!(u.get_opened_index(), 1);
    let expanded = draw(&w, &u, "02-service-details", 400, 1000);
    assert!(expanded.len() > list.len());
    tap(&w, 126., 521.);
    assert_eq!(u.get_opened_index(), -1);
    tap(&w, 160., 412.);
    assert_eq!(u.get_tab(), 1);
    assert_eq!(u.get_history().row_count(), 0);
    let empty = draw(&w, &u, "03-history", 400, 800);
    u.set_history(ModelRc::new(Rc::new(VecModel::from(vec![HistoryItem {
        when: "Сегодня, 23:54".into(),
        summary: "снимок: работают 4 · хосты отвечают 7/8 · среднее время TCP 84 мс · GLM · Zhipu 84 мс, Groq 41 мс, Cloudflare 120 мс, SambaNova ✗, GigaChat ✗".into(),
        hits: 7,
        probes: 8,
        timing: "среднее время TCP 84 мс".into(), h: 132,
    }]))));
    // Тепловая карта и сети: синтетические данные только для рендера.
    let heat = |from: i32| {
        ModelRc::new(Rc::new(VecModel::from(
            (from..from + 8)
                .map(|hour| HeatCell {
                    hour,
                    level: match hour {
                        3 => 0,
                        9 | 10 | 14 => 3,
                        21 | 22 => 1,
                        _ => 2,
                    },
                    label: match hour {
                        3 => "—".into(),
                        9 | 10 | 14 => "100%".into(),
                        21 | 22 => "25%".into(),
                        _ => "75%".into(),
                    },
                })
                .collect::<Vec<_>>(),
        )))
    };
    u.set_heat_a(heat(0));
    u.set_heat_b(heat(8));
    u.set_heat_c(heat(16));
    u.set_heat_line(
        "Доля ответивших хостов по часу проверки (UTC+9), всего проверок: 12. Лучше всего в 09:00 (100%, проверок 3), хуже всего в 21:00 (25%, проверок 2). Пустая клетка — проверок в этот час не было.".into(),
    );
    u.set_network_stats(
        "Сравнение сетей по истории (тип сети записывается с версии 1.7.0):\nWi-Fi: проверок 5 · отвечали 96% · средний пинг 64 мс\nмобильная: проверок 4 · отвечали 41% · средний пинг 210 мс\nVPN поверх мобильной: проверок 3 · отвечали 88% · средний пинг 140 мс".into(),
    );
    u.set_history_stats("Аптайм по истории (12 проверок): GLM 11/12 · Groq 10/12 · Cloudflare 12/12".into());
    draw(&w, &u, "03b-history-list", 400, 800);
    draw(&w, &u, "03b2-history-narrow", 320, 640);
    u.set_light(true);
    draw(&w, &u, "03b3-history-light", 400, 800);
    u.set_light(false);
    u.set_incidents_stats(
        "По 12 проверкам из приложения и фоновой проверке: инцидентов 2 · сейчас не отвечают: 1.".into(),
    );
    u.set_incidents(ModelRc::new(Rc::new(VecModel::from(vec![
        IncidentItem {
            title: "Groq".into(),
            detail: "перестал отвечать 23.12.2026 10:00 · по последней проверке (23.12.2026 12:00) не отвечает · причина: таймаут".into(),
            ongoing: true, h: 92,
        },
        IncidentItem {
            title: "Без ответов с устройства".into(),
            detail: "ни один хост не ответил (1 проверка) · с 23.12.2026 11:00 · снова ответили 23.12.2026 12:00 · причина неизвестна".into(),
            ongoing: false, h: 108,
        },
    ]))));
    u.set_history_mode(1);
    draw(&w, &u, "03c-incidents", 400, 800);
    u.set_history_mode(0);
    u.set_incidents(ModelRc::new(Rc::new(VecModel::<IncidentItem>::default())));
    u.set_history(ModelRc::new(Rc::new(VecModel::<HistoryItem>::default())));
    assert!(
        list.iter()
            .zip(empty.iter())
            .filter(|(a, b)| a != b)
            .count()
            > 2500
    );
    tap(&w, 352., 68.);
    assert!(u.get_show_info());
    assert!(!u.get_checking());
    let info = draw(&w, &u, "04-info", 400, 800);
    // A user can copy using an explicit action, not by holding a plain label.
    // 400x800: (80,145) is inside the version heading in this real layout.
    {
        use slint::platform::{PointerEventButton, WindowEvent};
        let explicit = Rc::new(Cell::new(0));
        for n in 0..3 {
            let count = explicit.clone();
            let called = move || count.set(count.get() + 1);
            match n {
                0 => u.on_copy_summary(called),
                1 => u.on_copy_history(called),
                _ => u.on_copy_journal(called),
            }
        }
        let position = slint::LogicalPosition::new(80., 145.);
        let button = PointerEventButton::Left;
        w.dispatch_event(WindowEvent::PointerPressed {position, button});
        settle();
        settle();
        let held = draw(&w, &u, "04e-static-label-held", 400, 800);
        for y in 122..169 {
            assert_eq!(held[y*400+24..y*400+280], info[y*400+24..y*400+280],
                       "ordinary label changed appearance as if selected");
        }
        w.dispatch_event(WindowEvent::PointerReleased {position, button});
        assert_eq!(clipboard_writes.get(), 0, "holding a label must not copy via Slint");
        assert_eq!(explicit.get(), 0, "holding a label must not request app-level copy");
        tap(&w, 110., 766.); // Explicit “Скопировать сводку” row (near bottom).
        assert_eq!(explicit.get(), 1);
    }
    u.set_updating(true);
    draw(&w, &u, "04d-updating", 400, 800);
    u.set_updating(false);
    u.set_light(true);
    draw(&w, &u, "04b-light", 400, 800);
    u.set_light(false);
    assert_ne!(info, empty);
    tap(&w, 352., 68.);
    assert!(!u.get_show_info());
    u.set_tab(0);
    u.set_light(true);
    draw(&w, &u, "04c-light-main", 400, 800);
    u.set_light(false);
    assert_eq!(u.get_tab(), 0);
    // Орбитальный индикатор проверки в герое.
    u.set_checking(true);
    u.set_measured(3);
    u.set_reached(2);
    draw(&w, &u, "07-checking", 400, 800);
    u.set_checking(false);
    u.set_measured(0);
    u.set_reached(0);
    draw(&w, &u, "05-compact", 640, 360);
    draw(&w, &u, "06-small", 320, 640);
    u.set_light(true);
    draw(&w, &u, "06b-light-narrow", 320, 640);
    u.set_light(false);
    assert_eq!(u.get_measured(), 0);
    u.hide().unwrap();
}
#[test]
fn reported_measurements_only() {
    let prefix = "старый снимок · хосты отвечают ";
    assert_eq!(
        measurements(&format!("{prefix}3/8 · средний пинг 40 мс")),
        Some((3, 8, "средний пинг 40 мс"))
    );
    for tail in [
        "8/0 · среднее время TCP",
        "9/8 · среднее время TCP",
        "x/8 · TCP",
        "0/25 · TCP",
        "0/8",
    ] {
        assert!(measurements(&format!("{prefix}{tail}")).is_none());
    }
    assert!(measurements("старая произвольная запись").is_none());
}

// No host probe or network is invoked: the test deliberately starts with an empty local catalogue state.
fn audit_window() -> (Rc<MinimalSoftwareWindow>, AppWindow, Rc<Timer>) {
    fn no_results(_: Hosts, _: Sender<Msg>) {}
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    platform::set_platform(Box::new(Headless(window.clone(), Rc::new(Cell::new(0))))).unwrap();
    let (ui, poll) = make_ui_with_checks(no_results, no_results, Err(io::Error::other("host fixture")));
    ui.set_history_error("".into());
    ui.show().unwrap();
    (window, ui, poll)
}

// The unknown-status dot uses a circle, not an ellipse at a new aspect ratio.
// Measure the actual monochrome raster in the first service row.
fn assert_round_status(pixels: &[slint::Rgb8Pixel], width: u32, cy: usize) {
    let mut bounds = (usize::MAX, usize::MAX, 0, 0);
    for y in cy-8..=cy+8 {
        for x in 32..48 {
            let px = pixels[y * width as usize + x];
            if px.r == px.g && px.g == px.b && (70..=130).contains(&px.r) {
                bounds = (bounds.0.min(x), bounds.1.min(y), bounds.2.max(x), bounds.3.max(y));
            }
        }
    }
    assert!(bounds.0 != usize::MAX, "status icon missing");
    assert_eq!((bounds.2-bounds.0+1, bounds.3-bounds.1+1), (8,8), "status shape changed");
}
#[test]
fn audit_menu_has_48px_target_at_phone_widths() {
    let (w, u, _poll) = audit_window();
    for (width, height) in [(320,640), (393,851), (430,932)] {
        let pixels = draw(&w, &u, &format!("audit-{width}-services"), width, height);
        assert_round_status(&pixels, width, 469);
        let x = width as f32 - 48.;
        // The entire 48px menu square, not merely the tiny ellipsis, is active.
        tap(&w, x, 34.);
        assert!(u.get_show_info(), "{width}: top edge of menu is not active");
        tap(&w, x, 78.);
        assert!(!u.get_show_info(), "{width}: bottom edge of menu is not active");
    }
}
#[test]
fn audit_landscape_two_rows_remain_reachable() {
    let (w, u, _poll) = audit_window();
    let pixels = draw(&w, &u, "audit-landscape-services", 640, 360);
    assert_round_status(&pixels, 640, 193);
    // Two different service cards fit below the controls, and both can be opened.
    for (idx, y) in [(0, 187.), (1, 243.)] {
        tap(&w, 100., y);
        assert_eq!(u.get_opened_index(), idx, "card {idx} not reachable at {y}");
        tap(&w, 100., y);
        assert_eq!(u.get_opened_index(), -1);
    }
}
#[test]
fn audit_interrupted_single_does_not_keep_checking_label() {
    let (_w, u, _poll) = audit_window();
    u.invoke_check_one(2);
    assert!(u.get_checking());
    let start = Instant::now();
    while u.get_checking() && start.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(15));
        platform::update_timers_and_animations();
    }
    assert!(!u.get_checking());
    let groq = u.get_items().row_data(2).unwrap();
    assert!(u.get_updated().contains("прервана"));
    assert!(!groq.ping.contains("проверяю"), "card claims to still be checking: {}", groq.ping);
    assert!(u.get_recommendation().contains("прервана"), "stale pending recommendation: {}", u.get_recommendation());
    assert_eq!(u.get_measured(), 0);
    assert_eq!(u.get_history().row_count(), 0);
}

#[test]
fn audit_incomplete_full_keeps_measured_card_without_receipt() {
    fn partial(hosts: Hosts, tx: Sender<Msg>) {
        tx.send(Msg::Ping { idx: hosts[0].0, text: "Синтетический ответ".into(), ok: true, ms: Some(5) }).unwrap();
        tx.send(Msg::Done).unwrap();
    }
    fn full(hosts: Hosts, tx: Sender<Msg>) {
        tx.send(Msg::Ping { idx: hosts[0].0, text: "Синтетический ответ".into(), ok: true, ms: Some(6) }).unwrap();
        tx.send(Msg::Done).unwrap();
    }
    let (_w, base, _poll) = audit_window();
    base.hide().unwrap();
    let (ui, _timer) = make_ui_with_checks(partial, full, Err(io::Error::other("host fixture")));
    let wait = || {
        let start = Instant::now();
        while ui.get_checking() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(15));
            platform::update_timers_and_animations();
        }
        assert!(!ui.get_checking());
    };
    ui.invoke_check_all(); wait();
    assert!(ui.get_interrupted());
    assert_eq!((ui.get_reached(), ui.get_measured(), ui.get_history().row_count()), (1,1,0));
    assert!(ui.get_measure_label().contains("прервана"));
    let items = ui.get_items();
    assert_eq!(items.row_data(1).unwrap().ping_state, 1);
    assert!(items.row_data(2).unwrap().ping.contains("не завершён"));
    ui.invoke_check_one(2); wait();
    assert!(!ui.get_interrupted(), "a fresh complete sample must clear the interruption");
    assert_eq!((ui.get_reached(), ui.get_measured(), ui.get_history().row_count()), (1,1,0));
    assert_eq!(ui.get_measure_label().as_str(), "Хост ответил");
}
