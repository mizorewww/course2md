//! The Windows notification area: closing the window leaves the app running behind an
//! icon there, as closing it on macOS leaves the app in the Dock.
//!
//! One hidden window receives the icon's messages, and those of a second launch, which
//! shows the running app instead of starting another over the same library. It is an
//! ordinary top-level window, never shown: a message-only one is neither found by the
//! second launch nor told that Explorer restarted.
//!
//! The window procedure runs inside the app's message loop, possibly while GPUI is
//! updating the app, so it only sends events to [`listen`].
use crate::Desktop;
use gpui::{App, AsyncApp, WeakEntity, Window};
use raw_window_handle::RawWindowHandle;
use std::cell::RefCell;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT,
                NOTIFY_ICON_DATA_FLAGS, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyMenu, FindWindowW, GetSystemMetrics,
                GetWindowThreadProcessId, HICON, IMAGE_ICON, LR_SHARED, LoadImageW, MF_SEPARATOR,
                MF_STRING, PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
                SM_CYSMICON, SW_HIDE, SW_SHOW, SetForegroundWindow, SetMenuDefaultItem,
                ShowWindowAsync, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_NULL, WM_USER, WNDCLASSW,
                WS_OVERLAPPED,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// What someone asked of the icon, or a second launch of the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Show,
    Quit,
}

/// The icon's own messages, with what happened in the low word of `lparam`.
const ICON_MESSAGE: u32 = WM_APP + 1;
/// A second launch asks for the window.
const SHOW_MESSAGE: u32 = WM_APP + 2;
/// `NIN_KEYSELECT`: Enter or Space on the focused icon.
const KEY_SELECT: u32 = WM_USER + 1;
const ICON_ID: u32 = 1;
const MENU_SHOW: usize = 1;
const MENU_QUIT: usize = 2;

struct Tray {
    events: smol::channel::Sender<Event>,
    /// Broadcast when the taskbar is created, again after Explorer restarts.
    taskbar_created: u32,
    /// Whether the notification area took the icon.
    icon: bool,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    static WINDOW: RefCell<Option<HWND>> = const { RefCell::new(None) };
}

/// The hidden window's class: one per profile, so an app running on another
/// configuration folder is another app.
fn class_name() -> HSTRING {
    let profile = course2md::config::config_dir();
    let profile = std::path::absolute(&profile).unwrap_or(profile);
    let id = course2md::digest::digest(profile.to_string_lossy().to_lowercase().as_bytes());
    HSTRING::from(format!("course2md.tray.{}", &id[..16]))
}

/// Shows the app already running on this profile, if there is one.
pub fn show_running_app() -> bool {
    unsafe {
        let Ok(window) = FindWindowW(&class_name(), PCWSTR::null()) else {
            return false;
        };
        // This process was just started by the person and may take the foreground; the
        // running one may not unless it is handed on.
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        PostMessageW(Some(window), SHOW_MESSAGE, WPARAM(0), LPARAM(0)).is_ok()
    }
}

/// Puts the icon in the notification area and acts on it for `view` until the app quits.
pub fn install(view: WeakEntity<Desktop>, window: &mut Window, cx: &mut App) {
    let (events, received) = smol::channel::unbounded();
    if let Err(error) = create(events) {
        eprintln!("course2md: no notification area icon: {error}");
        return;
    }
    let handle = window.window_handle();
    cx.on_app_quit(|_| {
        remove();
        async {}
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(event) = received.recv().await {
            match event {
                Event::Show => show(handle, cx),
                Event::Quit => {
                    let quit = view.update(cx, |this, cx| {
                        let quit = this.request_close(cx);
                        // Not saved: the window says why, and stays.
                        (quit, !quit && !this.work.read(cx).closing)
                    });
                    match quit {
                        Ok((false, false)) => {}
                        Ok((false, true)) => show(handle, cx),
                        Ok((true, _)) | Err(_) => cx.update(|cx| cx.quit()),
                    }
                }
            }
        }
    })
    .detach();
}

/// Whether an icon can bring a hidden window back.
pub fn available() -> bool {
    TRAY.with_borrow(|tray| tray.as_ref().is_some_and(|tray| tray.icon))
}

/// Hides the window behind the icon, saying so the `first` time.
pub fn hide(window: &Window, first: bool, cx: &mut App) {
    let Some(native) = native(window) else {
        return;
    };
    // Hiding calls back into GPUI, which is updating the app now.
    cx.spawn(async move |_| {
        let _ = unsafe { ShowWindowAsync(native, SW_HIDE) };
    })
    .detach();
    if first {
        announce();
    }
}

fn show(handle: gpui::AnyWindowHandle, cx: &mut AsyncApp) {
    let native = handle.update(cx, |_, window, _| native(window)).ok();
    let Some(native) = native.flatten() else {
        return;
    };
    let _ = unsafe { ShowWindowAsync(native, SW_SHOW) };
    // Restores a minimized window and brings it to the front.
    let _ = handle.update(cx, |_, window, _| window.activate_window());
}

fn native(window: &Window) -> Option<HWND> {
    match raw_window_handle::HasWindowHandle::window_handle(window)
        .ok()?
        .as_raw()
    {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as _)),
        _ => None,
    }
}

fn create(events: smol::channel::Sender<Event>) -> windows::core::Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = class_name();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hInstance: instance.into(),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        });
        TRAY.set(Some(Tray {
            events,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            icon: false,
        }));
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            &class,
            w!("course2md"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        WINDOW.set(Some(window));
        // Without a taskbar yet, TaskbarCreated adds it later.
        add(window);
    }
    Ok(())
}

fn data(window: HWND, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ICON_ID,
        uFlags: flags,
        ..Default::default()
    }
}

/// Copies `text` into a fixed field, cut to leave its terminating zero.
fn write(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    let mut length = 0;
    for character in text.chars() {
        let mut units = [0; 2];
        let units = character.encode_utf16(&mut units);
        if length + units.len() > room {
            break;
        }
        field[length..length + units.len()].copy_from_slice(units);
        length += units.len();
    }
    field[length] = 0;
}

fn add(window: HWND) {
    unsafe {
        // Resource 1 is the app's icon (windows.rc).
        let icon = GetModuleHandleW(None).and_then(|instance| {
            LoadImageW(
                Some(instance.into()),
                PCWSTR(1 as _),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_SHARED,
            )
        });
        let mut data = data(window, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        data.uCallbackMessage = ICON_MESSAGE;
        data.hIcon = icon.map(|icon| HICON(icon.0)).unwrap_or_default();
        write(&mut data.szTip, "course2md");
        // Windows also announces a new taskbar when the display's scale changes, with
        // the icon still there: adding it a second time would fail.
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        let added = Shell_NotifyIconW(NIM_ADD, &data).as_bool();
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        TRAY.with_borrow_mut(|tray| {
            if let Some(tray) = tray {
                tray.icon = added;
            }
        });
    }
}

/// Says once where the app went.
fn announce() {
    let Some(window) = WINDOW.with_borrow(|window| *window) else {
        return;
    };
    let mut data = data(window, NIF_INFO);
    data.dwInfoFlags = NIIF_INFO;
    write(&mut data.szInfoTitle, course2md::tr!("course2md 仍在运行"));
    write(
        &mut data.szInfo,
        course2md::tr!("任务会继续。点击通知区域的图标可重新打开窗口，右键点击可退出。"),
    );
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn remove() {
    if let Some(window) = WINDOW.with_borrow(|window| *window) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(window, Default::default())) };
    }
}

fn send(event: Event) {
    TRAY.with_borrow(|tray| {
        if let Some(tray) = tray {
            let _ = tray.events.try_send(event);
        }
    });
}

unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        ICON_MESSAGE => {
            match lparam.0 as u32 & 0xffff {
                NIN_SELECT | KEY_SELECT | NIN_BALLOONUSERCLICK => send(Event::Show),
                WM_CONTEXTMENU => {
                    // The icon's anchor, in signed screen coordinates.
                    let position = POINT {
                        x: i32::from(wparam.0 as u16 as i16),
                        y: i32::from((wparam.0 >> 16) as u16 as i16),
                    };
                    if let Some(event) = unsafe { choose(window, position) } {
                        send(event);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        SHOW_MESSAGE => {
            send(Event::Show);
            LRESULT(0)
        }
        // This window goes with the app: without it nothing would bring the app back.
        WM_CLOSE => LRESULT(0),
        _ => {
            let created = TRAY.with_borrow(|tray| tray.as_ref().map(|tray| tray.taskbar_created));
            if created == Some(message) && message != 0 {
                add(window);
            }
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
    }
}

/// The icon's menu, in the interface language of the moment.
unsafe fn choose(window: HWND, position: POINT) -> Option<Event> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let show = HSTRING::from(course2md::tr!("打开 course2md"));
        let quit = HSTRING::from(course2md::tr!("退出 course2md"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_SHOW, &show);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, &quit);
        let _ = SetMenuDefaultItem(menu, MENU_SHOW as u32, 0);
        // Without the foreground the menu would not close on a click elsewhere, and
        // without the message after it the next one might not open.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            position.x,
            position.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match chosen.0 as usize {
            MENU_SHOW => Some(Event::Show),
            MENU_QUIT => Some(Event::Quit),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_text_is_cut_between_characters_and_stays_terminated() {
        let mut field = [7; 5];
        super::write(&mut field, "ab");
        assert_eq!(field[..3], [97, 98, 0]);
        super::write(&mut field, "abc😀");
        assert_eq!(field[..4], [97, 98, 99, 0]);
    }
}
