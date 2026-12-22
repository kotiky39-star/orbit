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
struct Headless(Rc<MinimalSoftwareWindow>);
impl platform::Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}
fn settle() {
    for _ in 0..10 {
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
    platform::set_platform(Box::new(Headless(w.clone()))).unwrap();
    let (u, _poll) = make_ui(
        live_check,
        Ok(std::env::temp_dir().join(format!("orbit-ui-nonexistent-{}", std::process::id()))),
    );
    u.show().unwrap();
    assert_eq!(u.get_host_count(), 8);
    assert_eq!(u.get_items().row_count(), 11);
    assert_eq!(u.get_measured(), 0);
    assert_eq!(u.get_reached(), 0);
    let list = draw(&w, &u, "01-services", 400, 800);
    tap(&w, 126., 335.);
    assert_eq!(u.get_opened_index(), 1);
    let expanded = draw(&w, &u, "02-service-details", 400, 800);
    assert!(
        list.iter()
            .zip(expanded.iter())
            .filter(|(a, b)| a != b)
            .count()
            > 1500
    );
    tap(&w, 126., 335.);
    assert_eq!(u.get_opened_index(), -1);
    tap(&w, 155., 225.);
    assert_eq!(u.get_tab(), 1);
    assert_eq!(u.get_history().row_count(), 0);
    let empty = draw(&w, &u, "03-history", 400, 800);
    assert!(
        list.iter()
            .zip(empty.iter())
            .filter(|(a, b)| a != b)
            .count()
            > 2500
    );
    tap(&w, 356., 35.);
    assert!(u.get_show_info());
    assert!(!u.get_checking());
    let info = draw(&w, &u, "04-info", 400, 800);
    assert_ne!(info, empty);
    tap(&w, 356., 35.);
    assert!(!u.get_show_info());
    tap(&w, 60., 225.);
    assert_eq!(u.get_tab(), 0);
    draw(&w, &u, "05-compact", 640, 360);
    draw(&w, &u, "06-small", 320, 640);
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
