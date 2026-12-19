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
        .with_icon(Icon::from_rgba(crate::wallpaper::logo(32).into_raw(), 32, 32).ok()?)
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
