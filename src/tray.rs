// Windows and macOS only, Linux would need GTK.

#[cfg(any(windows, target_os = "macos"))]
pub type Tray = tray_icon::TrayIcon;
#[cfg(not(any(windows, target_os = "macos")))]
pub type Tray = ();

#[cfg(any(windows, target_os = "macos"))]
pub fn show(proxy: winit::event_loop::EventLoopProxy<crate::UserEvent>) -> Option<Tray> {
    use std::sync::{Arc, Mutex};

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    use crate::UserEvent;
    use crate::resident::Request;

    let open = || Request::Open(dirs::home_dir().unwrap_or_default());
    let menu = Menu::new();
    let new = MenuItem::with_id("new", "New window", true, None);
    let quit = MenuItem::with_id("quit", "Quit ffs", true, None);
    menu.append_items(&[&new, &PredefinedMenuItem::separator(), &quit]).ok()?;

    let for_menu = Mutex::new(proxy.clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let request = if event.id == "quit" { Request::Quit } else { open() };
        let _ = for_menu.lock().unwrap().send_event(UserEvent::Request(request));
    })));
    let for_icon = Mutex::new(proxy);
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            let _ = for_icon.lock().unwrap().send_event(UserEvent::Request(open()));
        }
    }));

    TrayIconBuilder::new()
        .with_tooltip("ffs")
        .with_icon(Icon::from_rgba(picture(), SIZE, SIZE).ok()?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .inspect_err(|e| eprintln!("ffs: no icon next to the clock: {e}"))
        .ok()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn show(_: winit::event_loop::EventLoopProxy<crate::UserEvent>) -> Option<Tray> {
    None
}

#[cfg(any(windows, target_os = "macos"))]
const SIZE: u32 = 32;

#[cfg(any(windows, target_os = "macos"))]
fn picture() -> Vec<u8> {
    let accent = crate::theme::Theme::find("ffs").expect("our own").accent;
    let line = |p: (f32, f32), a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
    };
    (0..SIZE * SIZE)
        .flat_map(|i| {
            let p = ((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
            let (qx, qy) = ((p.0 - 16.0).abs() - 7.0, (p.1 - 16.0).abs() - 7.0);
            let square = (8.5 - qx.max(0.0).hypot(qy.max(0.0))).clamp(0.0, 1.0);
            let strokes = [((9.0, 10.5), (14.5, 16.0)), ((14.5, 16.0), (9.0, 21.5)), ((17.0, 21.5), (23.0, 21.5))];
            let near = strokes.iter().map(|&(a, b)| line(p, a, b)).fold(f32::MAX, f32::min);
            let [r, g, b] = crate::theme::mix(accent, [255; 3], (2.0 - near).clamp(0.0, 1.0));
            [r, g, b, (square * 255.0) as u8]
        })
        .collect()
}
