//! The tray on Windows: an icon in the notification area. A hidden window on a
//! thread of its own hears from it, and from a second Zuse on the same data.

use std::cell::OnceCell;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use futures::channel::mpsc::UnboundedSender;
use futures::executor::block_on;
use resvg::tiny_skia::Pixmap;
use windows::Win32::Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, COLOR_WINDOW, CreateDIBSection, DIB_RGB_COLORS, GetSysColor,
    HBITMAP,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{CreateMutexW, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned, PCSTR, PCWSTR, w};

use crate::menu::{Action, Item, Row};
use crate::{Event, REPLY_TIME, faces, icons};

const WINDOW_CLASS: PCWSTR = w!("ZuseTray");
/// The message the icon sends the window.
const FROM_ICON: u32 = WM_APP;
/// Marks a message from a second Zuse, "ZUSE" in ASCII.
const FROM_ZUSE: usize = 0x5a55_5345;

pub(crate) struct Tray {
    menu: Arc<Mutex<Vec<Item>>>,
    /// The hidden window, from when this process has the icon.
    window: Arc<OnceLock<isize>>,
}

impl Tray {
    pub(crate) fn start(data_dir: &Path, events: UnboundedSender<Event>) -> Self {
        let instance = crate::instance(data_dir);
        let (menu, window) = (Arc::default(), Arc::default());
        let tray = Self { menu, window };
        let (menu, window) = (tray.menu.clone(), tray.window.clone());
        let run = move || {
            if let Err(error) = run(&instance, menu, &window, events) {
                tracing::warn!(%error, "no tray icon");
            }
        };
        let thread = std::thread::Builder::new().name("zuse-tray".to_owned());
        if let Err(error) = thread.spawn(run) {
            tracing::warn!(%error, "could not start the tray");
        }
        tray
    }

    pub(crate) fn show(&self, menu: Vec<Item>) {
        *self.menu.lock().unwrap() = menu;
    }

    pub(crate) fn notify(&self, title: &str, body: &str) {
        let Some(window) = self.window() else { return };
        let mut icon = icon_of(window);
        icon.uFlags = NIF_INFO;
        write(&mut icon.szInfoTitle, title);
        write(&mut icon.szInfo, body);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) };
    }

    fn window(&self) -> Option<HWND> {
        self.window.get().map(|window| HWND(*window as _))
    }
}

impl Drop for Tray {
    /// Waits for the icon to go. One that is left when the process ends stays
    /// in the notification area until the pointer passes over it.
    fn drop(&mut self) {
        if let Some(window) = self.window() {
            send(window, WM_CLOSE, LPARAM(0));
        }
    }
}

pub(crate) fn hand_over(data_dir: &Path, url: &str) -> bool {
    let instance = HSTRING::from(crate::instance(data_dir));
    let Ok(window) = (unsafe { FindWindowW(WINDOW_CLASS, &instance) }) else {
        return false;
    };
    let mut process = 0;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        // The user started this process, so it may let the other one's window
        // come to the front.
        let _ = AllowSetForegroundWindow(process);
    }
    let message = COPYDATASTRUCT {
        dwData: FROM_ZUSE,
        cbData: url.len() as u32,
        lpData: url.as_ptr() as _,
    };
    send(window, WM_COPYDATA, LPARAM(&raw const message as isize)) == 1
}

/// Sends a message and returns the answer, 0 when none comes in time.
fn send(window: HWND, message: u32, lparam: LPARAM) -> usize {
    let mut answer = 0;
    let how = SMTO_ABORTIFHUNG;
    let answer_to = Some(&raw mut answer);
    let limit = REPLY_TIME.as_millis() as u32;
    unsafe { SendMessageTimeoutW(window, message, WPARAM(0), lparam, how, limit, answer_to) };
    answer
}

/// Shows the icon once no other Zuse on the same data does, until the window
/// closes.
fn run(
    instance: &str,
    menu: Arc<Mutex<Vec<Item>>>,
    window: &OnceLock<isize>,
    events: UnboundedSender<Event>,
) -> windows::core::Result<()> {
    let turn = HSTRING::from(format!("Local\\ZuseTray-{instance}"));
    unsafe {
        // It passes on when the process that has it ends, however it ends.
        let turn = Owned::new(CreateMutexW(None, false, &turn)?);
        WaitForSingleObject(*turn, INFINITE);

        let program: HINSTANCE = GetModuleHandleW(None)?.into();
        let state = State {
            menu,
            events,
            white: draw_mark("#fff")?,
            black: draw_mark("#000")?,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        };
        STATE.with(|cell| cell.set(state).ok());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_procedure),
            hInstance: program,
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        });
        // An ordinary window that is never shown. A message-only one would not
        // hear that the taskbar is new.
        let hidden = CreateWindowExW(
            Default::default(),
            WINDOW_CLASS,
            &HSTRING::from(instance),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(program),
            None,
        )?;
        let _ = window.set(hidden.0 as isize);
        STATE.with(|state| state.get().map(|state| state.show_icon(hidden)));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// Zuse's mark in `color`, at the size the notification area has.
fn draw_mark(color: &str) -> windows::core::Result<Owned<HICON>> {
    let side = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let mark = icons::mark(color, icons::MARGIN, side as u32).ok_or(E_FAIL)?;
    let pixels = mark.pixels().iter().flat_map(|pixel| {
        let color = pixel.demultiply();
        [color.blue(), color.green(), color.red(), color.alpha()]
    });
    let pixels: Vec<_> = pixels.collect();
    // Windows wants a mask as well, but the alpha of the pixels is what counts.
    let mask = vec![0; pixels.len()];
    unsafe {
        let icon = CreateIcon(None, side, side, 1, 32, mask.as_ptr(), pixels.as_ptr())?;
        Ok(Owned::new(icon))
    }
}

/// Whether the taskbar is light. The user chooses that, and without a choice it
/// is dark. A contrast theme gives it the colour of windows instead.
fn taskbar_is_light() -> bool {
    if has_contrast_theme() {
        let color = unsafe { GetSysColor(COLOR_WINDOW) }.to_le_bytes();
        return color.into_iter().map(u32::from).sum::<u32>() > 3 * 127;
    }
    let mut light = 0u32;
    let mut size = size_of_val(&light) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
    };
    read.is_ok() && light != 0
}

/// Makes this program's menus dark if the user has dark apps, and light again if
/// not. Windows has no public way, only these functions without a name, which
/// many other programs use as well.
fn follow_dark_theme() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const ALLOW_DARK: i32 = 1;
    unsafe {
        let library = w!("uxtheme.dll");
        let Ok(library) = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return;
        };
        let function = |number: usize| GetProcAddress(library, PCSTR(number as _));
        let (set, flush) = (
            function(SET_PREFERRED_APP_MODE),
            function(FLUSH_MENU_THEMES),
        );
        if let (Some(set), Some(flush)) = (set, flush) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            set(ALLOW_DARK);
            flush();
        }
    }
}

fn has_contrast_theme() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let (size, to) = (contrast.cbSize, Some((&raw mut contrast).cast()));
    let read = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, to, Default::default()) };
    read.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

thread_local! {
    /// What the window procedure needs, on the tray's thread.
    static STATE: OnceCell<State> = const { OnceCell::new() };
}

struct State {
    menu: Arc<Mutex<Vec<Item>>>,
    events: UnboundedSender<Event>,
    /// Zuse's mark for a dark taskbar and for a light one.
    white: Owned<HICON>,
    black: Owned<HICON>,
    /// Every window hears this when the taskbar starts, or starts again.
    taskbar_created: u32,
}

extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    STATE
        .with(|state| state.get()?.answer(window, message, wparam, lparam))
        .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

impl State {
    /// None for a message that is left to Windows.
    fn answer(&self, window: HWND, message: u32, at: WPARAM, about: LPARAM) -> Option<LRESULT> {
        const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
        match message {
            FROM_ICON => match about.0 as u32 & 0xffff {
                NIN_SELECT | KEY_SELECT | NIN_BALLOONUSERCLICK => self.pick(Action::OpenZuse),
                WM_CONTEXTMENU => {
                    let (x, y) = (at.0 as i16, (at.0 >> 16) as i16);
                    match self.choose(window, x.into(), y.into()) {
                        Ok(Some(action)) => self.pick(action),
                        Ok(None) => {}
                        Err(error) => tracing::warn!(%error, "could not open the tray menu"),
                    }
                }
                _ => {}
            },
            WM_COPYDATA => {
                let sent = unsafe { &*(about.0 as *const COPYDATASTRUCT) };
                if sent.dwData != FROM_ZUSE {
                    return None;
                }
                let url = match sent.cbData as usize {
                    0 => &[],
                    length => unsafe { std::slice::from_raw_parts(sent.lpData.cast(), length) },
                };
                let url = String::from_utf8_lossy(url).into_owned();
                let taken = block_on(crate::launched(&self.events, url));
                return Some(LRESULT(taken.into()));
            }
            // Among other changes, the taskbar's from dark to light.
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
                let mut icon = icon_of(window);
                icon.uFlags = NIF_ICON;
                icon.hIcon = self.mark();
                let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) };
            }
            WM_DESTROY => unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_of(window));
                PostQuitMessage(0);
            },
            _ if message == self.taskbar_created => self.show_icon(window),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn show_icon(&self, window: HWND) {
        let mut icon = icon_of(window);
        icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        icon.uCallbackMessage = FROM_ICON;
        icon.hIcon = self.mark();
        icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        write(&mut icon.szTip, "Zuse");
        let shown = unsafe {
            Shell_NotifyIconW(NIM_ADD, &icon).as_bool()
                && Shell_NotifyIconW(NIM_SETVERSION, &icon).as_bool()
        };
        let _ = self.events.unbounded_send(Event::Shown(shown));
    }

    /// Zuse's mark in the colour of the taskbar's own icons.
    fn mark(&self) -> HICON {
        if taskbar_is_light() {
            *self.black
        } else {
            *self.white
        }
    }

    fn pick(&self, action: Action) {
        let _ = self.events.unbounded_send(Event::Picked(action));
    }

    /// Opens the menu at a place on the screen and waits for a choice.
    fn choose(&self, window: HWND, x: i32, y: i32) -> windows::core::Result<Option<Action>> {
        let menu = self.menu.lock().unwrap().clone();
        let popup = Popup::new(&menu)?;
        follow_dark_theme();
        let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN;
        let row = unsafe {
            // A menu closes on a click elsewhere only if its window is in
            // front, and opens a second time only if a message follows.
            let _ = SetForegroundWindow(window);
            let row = TrackPopupMenuEx(*popup.menu, how.0, x, y, window, None);
            PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0))?;
            row.0 as usize
        };
        Ok(row.checked_sub(1).map(|row| popup.actions[row].clone()))
    }
}

/// The menu while it is open.
struct Popup {
    menu: Owned<HMENU>,
    /// What the rows do. A row's number is its place here, counted from 1.
    actions: Vec<Action>,
    faces: Vec<Owned<HBITMAP>>,
}

impl Popup {
    fn new(items: &[Item]) -> windows::core::Result<Self> {
        let mut popup = Self {
            menu: unsafe { Owned::new(CreatePopupMenu()?) },
            actions: Vec::new(),
            faces: Vec::new(),
        };
        let menu = *popup.menu;
        for item in items {
            unsafe {
                match item {
                    Item::Heading(label) => AppendMenuW(menu, MF_GRAYED, 0, &text(label))?,
                    Item::Row(row) => popup.add(menu, row)?,
                    Item::Submenu { label, rows, .. } => {
                        // The menu it is in destroys it.
                        let submenu = CreatePopupMenu()?;
                        AppendMenuW(menu, MF_POPUP, submenu.0 as usize, &text(label))?;
                        for row in rows {
                            popup.add(submenu, row)?;
                        }
                    }
                    Item::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                }
            }
        }
        Ok(popup)
    }

    fn add(&mut self, menu: HMENU, row: &Row) -> windows::core::Result<()> {
        self.actions.push(row.action.clone());
        let number = self.actions.len();
        unsafe { AppendMenuW(menu, MF_STRING, number, &text(&row.label))? };
        let side = unsafe { GetSystemMetrics(SM_CXSMICON) } as u32;
        let face = row.face.as_ref().and_then(|face| faces::draw(face, side));
        if let Some(face) = face {
            let face = bitmap(&face)?;
            let item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_BITMAP,
                hbmpItem: *face,
                ..Default::default()
            };
            unsafe { SetMenuItemInfoW(menu, number as u32, false, &item)? };
            self.faces.push(face);
        }
        Ok(())
    }
}

/// `label` for a menu, where a single & marks the letter that picks the row.
fn text(label: &str) -> HSTRING {
    label.replace('&', "&&").into()
}

/// A picture as menus take it: blue, green, red and alpha, from the top down.
fn bitmap(picture: &Pixmap) -> windows::core::Result<Owned<HBITMAP>> {
    let format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: picture.width() as i32,
            biHeight: -(picture.height() as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = std::ptr::null_mut();
    unsafe {
        let bitmap = CreateDIBSection(None, &format, DIB_RGB_COLORS, &mut pixels, None, 0)?;
        let pixels = pixels.cast::<[u8; 4]>();
        for (place, pixel) in picture.pixels().iter().enumerate() {
            let color = [pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()];
            pixels.add(place).write(color);
        }
        Ok(Owned::new(bitmap))
    }
}

/// Names the icon that belongs to `window`.
fn icon_of(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        ..Default::default()
    }
}

/// Puts `text` in a field that ends with a zero, as much of it as fits.
fn write(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    for (unit, text) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *unit = text;
    }
}
