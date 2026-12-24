use std::{
    cell::{Cell, RefCell},
    io,
    mem::zeroed,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{
        Accessibility::*, Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
        WindowsAndMessaging::*,
    },
};

use crate::{
    dialogs,
    favorites::{self, Favorite},
    terminal::{self, Terminal},
};

const HOST_CLASS: &str = "BashTab.Main";
const NEW: usize = 101;
const SAVE: usize = 102;
const FAVORITES: usize = 103;
const MANAGE: usize = 104;
const TAB_HEIGHT: i32 = 24;
const MIN_TAB_WIDTH: i32 = 112;
pub(crate) const CHROME: COLORREF = 0x00f8f5f3;
pub(crate) const SURFACE: COLORREF = 0x00ffffff;
const PANEL: COLORREF = 0x00f6f1ed;
pub(crate) const BORDER: COLORREF = 0x00d4c8bf;
pub(crate) const INK: COLORREF = 0x00473424;
pub(crate) const MUTED: COLORREF = 0x00776253;
const HEADING: COLORREF = 0x00633c20;
pub(crate) const SELECTED: COLORREF = 0x00f5e7dc;
const SELECTED_BORDER: COLORREF = 0x00ca9c77;
pub(crate) const FOCUS: COLORREF = 0x00b5723c;
const CLOSE_HOT: COLORREF = 0x002828c6;

const WINDOW_CHANGED: u32 = WM_APP + 1;
const CLOSE_TAB: u32 = WM_APP + 2;
const MOVE_TAB: u32 = WM_APP + 3;
const TAB_MENU: u32 = WM_APP + 4;
const SAVE_TAB: u32 = WM_APP + 5;
const FOCUS_TAB: u32 = WM_APP + 7;
const LAYOUT: u32 = WM_APP + 8;
const SYNC_TIMER: usize = 1;
const LAUNCH_TIMER: usize = 2;
const FALLBACK_TIMER: usize = 3;
const COMMAND_TIMER: usize = 4;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static HOST: Cell<HWND> = const { Cell::new(null_mut()) };
    static DRAG: Cell<Option<(usize, POINT)>> = const { Cell::new(None) };
    static MOVING_TAB: Cell<bool> = const { Cell::new(false) };
    static CURRENT_FAVORITE: Cell<bool> = const { Cell::new(false) };
    static CLOSE_HOVER: Cell<Option<usize>> = const { Cell::new(None) };
    static CLOSE_PRESSED: Cell<Option<usize>> = const { Cell::new(None) };
    static D_HELD: Cell<bool> = const { Cell::new(false) };
    static KEYBOARD: Cell<HHOOK> = const { Cell::new(null_mut()) };
    static PREVIEW: Cell<bool> = const { Cell::new(false) };
    static UI_FONT: Cell<HFONT> = const { Cell::new(null_mut()) };
    static DPI: Cell<u32> = const { Cell::new(96) };
}

struct Tab {
    name: String,
    terminal: Option<Terminal>,
    busy: bool,
    needs_attention: bool,
}

struct App {
    host: HWND,
    tabs: HWND,
    body: HWND,
    status: HWND,
    new_button: HWND,
    save_button: HWND,
    folder_button: HWND,
    manage_button: HWND,
    entries: Vec<Tab>,
    active: Option<usize>,
    favorites: Vec<Favorite>,
    favorites_file: Option<PathBuf>,
    launcher: Option<PathBuf>,
    waiting_since: Option<Instant>,
    polling: bool,
    preview: bool,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn error(owner: HWND, text: &str) {
    unsafe {
        MessageBoxW(
            owner,
            wide(text).as_ptr(),
            wide("BashTab").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn run() -> io::Result<()> {
    let preview = std::env::args()
        .nth(1)
        .filter(|arg| arg.starts_with("--preview"));
    PREVIEW.set(preview.is_some());
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        DPI.set(GetDpiForSystem().max(96));
        let mutex = if preview.is_some() {
            null_mut()
        } else {
            let mutex = CreateMutexW(null(), 0, wide("Local\\BashTab.Main").as_ptr());
            if mutex.is_null() {
                return Err(io::Error::last_os_error());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let existing = FindWindowW(wide(HOST_CLASS).as_ptr(), null());
                if !existing.is_null() {
                    ShowWindowAsync(existing, SW_RESTORE);
                    SetForegroundWindow(existing);
                }
                CloseHandle(mutex);
                return Ok(());
            }
            mutex
        };
        let class_name = if preview.is_some() {
            "BashTab.Preview"
        } else {
            HOST_CLASS
        };
        let controls = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TAB_CLASSES,
        };
        InitCommonControlsEx(&controls);
        let module = GetModuleHandleW(null());
        let class = wide(class_name);
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            hIcon: LoadIconW(module, 1 as *const u16),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as HBRUSH,
            lpszClassName: class.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(io::Error::last_os_error());
        }

        let title = if preview.is_some() {
            "BashTab 界面预览"
        } else {
            "BashTab"
        };
        let host = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(1000),
            scale(650),
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if host.is_null() {
            return Err(io::Error::last_os_error());
        }
        let small_icon = LoadImageW(
            module,
            1 as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        SendMessageW(host, WM_SETICON, ICON_SMALL as usize, small_icon as LPARAM);
        HOST.set(host);
        DPI.set(GetDpiForWindow(host).max(96));
        UI_FONT.set(make_font());

        let mut app = App::new(host, preview.is_some());
        if let Some(mode) = &preview {
            app.preview(mode);
        } else {
            match favorites::file().and_then(|file| Ok((favorites::load(&file)?, file))) {
                Ok((entries, file)) => {
                    app.favorites = entries;
                    app.favorites_file = Some(file);
                }
                Err(failure) => error(host, &format!("无法读取收藏\n{failure}")),
            }
            app.launcher = terminal::find_launcher();
            app.update_status();
        }
        app.layout();
        APP.with(|slot| slot.replace(Some(app)));

        let mut windows = null_mut();
        if preview.is_none() {
            windows = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                null_mut(),
                Some(window_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if windows.is_null() {
                SetTimer(host, FALLBACK_TIMER, 1500, None);
            }
        }

        ShowWindow(host, SW_SHOW);
        if preview.is_none() {
            PostMessageW(host, WINDOW_CHANGED, 0, 0);
        }

        let mut message = MSG::default();
        let result = loop {
            match GetMessageW(&mut message, null_mut(), 0, 0) {
                -1 => break Err(io::Error::last_os_error()),
                0 => break Ok(()),
                _ => {
                    let navigate = message.message == WM_KEYDOWN
                        && message.wParam == VK_TAB as usize
                        && GetParent(message.hwnd) == host;
                    if !navigate || IsDialogMessageW(host, &message) == 0 {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        };
        if !windows.is_null() {
            UnhookWinEvent(windows);
        }
        watch_keyboard(false);
        APP.with(|slot| {
            if let Some(app) = slot.take() {
                app.close_all();
            }
        });
        let current_font = UI_FONT.replace(null_mut());
        if !current_font.is_null() {
            DeleteObject(current_font);
        }
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
        result
    }
}

impl App {
    unsafe fn new(host: HWND, preview: bool) -> Self {
        // Mintty supplies its own DPI context when its window is reparented.
        let previous = SetThreadDpiHostingBehavior(DPI_HOSTING_BEHAVIOR_MIXED);
        let body = control(host, "Static", "", WS_CLIPCHILDREN, 0);
        SetThreadDpiHostingBehavior(previous);
        let tabs = control(
            host,
            "SysTabControl32",
            "",
            WS_TABSTOP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            0,
        );
        size_tabs(tabs);
        SetWindowSubclass(tabs, Some(tab_proc), 0, host as usize);
        let status = control(body, "Static", "", 0, 0);
        SetWindowSubclass(status, Some(status_proc), 0, usize::from(preview));
        Self {
            host,
            tabs,
            body,
            status,
            new_button: control(
                host,
                "Button",
                "新建",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                NEW,
            ),
            save_button: control(
                host,
                "Button",
                "收藏",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                SAVE,
            ),
            folder_button: control(
                host,
                "Button",
                "收藏夹",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                FAVORITES,
            ),
            manage_button: control(
                host,
                "Button",
                "管理收藏",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                MANAGE,
            ),
            entries: Vec::new(),
            active: None,
            favorites: Vec::new(),
            favorites_file: None,
            launcher: None,
            waiting_since: None,
            polling: false,
            preview,
        }
    }

    unsafe fn preview(&mut self, mode: &str) {
        let (titles, message): (&[&str], &str) = match mode {
            "--preview=empty" => (&[], "点击 + 选择目录，或从外部打开 Git Bash。"),
            "--preview=loading" => (&[], "正在打开 Git Bash…"),
            "--preview=error" => (&[], "无法打开 Git Bash，请检查安装路径。"),
            "--preview=edge" => (
                &[
                    "中文目录",
                    "非常长的项目名称用于预览标签滚动",
                    "MyBI",
                    "MyMeta",
                    "MyQuery",
                    "Project A",
                    "Project B",
                    "Project C",
                    "Project D",
                    "Project E",
                ],
                "预览 · 标签溢出",
            ),
            _ => (&["MyBI", "MyMeta", "MyQuery"], "MINGW64 /d/Dev/MyBI    $ ▉"),
        };
        for title in titles {
            self.entries.push(Tab {
                name: (*title).to_owned(),
                terminal: None,
                busy: false,
                needs_attention: false,
            });
        }
        self.active = (!titles.is_empty()).then_some(0);
        if self.active.is_some() {
            for name in ["MyBI", "MyMeta", "MyQuery"] {
                self.favorites.push(Favorite {
                    name: name.to_owned(),
                    directory: PathBuf::from(name),
                });
            }
        }
        self.rebuild_tabs();
        self.update_favorite_button();
        self.set_status(message);
        EnableWindow(self.save_button, self.active.is_some().into());
    }

    unsafe fn layout(&self) {
        let dpi = GetDpiForWindow(self.host).max(96);
        if dpi != DPI.get() {
            DPI.set(dpi);
            let old_font = UI_FONT.replace(make_font());
            for child in [
                self.tabs,
                self.new_button,
                self.status,
                self.save_button,
                self.folder_button,
                self.manage_button,
            ] {
                SendMessageW(child, WM_SETFONT, font() as WPARAM, 1);
            }
            size_tabs(self.tabs);
            if !old_font.is_null() {
                DeleteObject(old_font);
            }
        }
        let mut rect = RECT::default();
        GetClientRect(self.host, &mut rect);
        let (width, height) = (rect.right, rect.bottom);
        let tab_height = scale(TAB_HEIGHT);
        let button_width = tab_height;
        let folder_x = button_width;
        let tab_x = folder_x + button_width;
        let tab_limit = (width - tab_x - button_width * 2).max(0);
        let tab_width = self
            .entries
            .len()
            .checked_sub(1)
            .and_then(|last| {
                let first = tab_rect(self.tabs, 0)?;
                let last = tab_rect(self.tabs, last)?;
                // The native control needs room for its border before it hides the scroller.
                Some((last.right - first.left + scale(4)).max(0).min(tab_limit))
            })
            .unwrap_or(0);
        MoveWindow(
            self.new_button,
            tab_x + tab_width,
            0,
            button_width,
            tab_height,
            1,
        );
        MoveWindow(self.tabs, tab_x, 0, tab_width, tab_height, 1);
        style_tab_scroller(self.tabs);
        InvalidateRect(self.new_button, null(), 1);
        MoveWindow(self.save_button, 0, 0, button_width, tab_height, 1);
        MoveWindow(self.folder_button, folder_x, 0, button_width, tab_height, 1);
        MoveWindow(
            self.manage_button,
            (width - button_width).max(0),
            0,
            button_width,
            tab_height,
            1,
        );
        let body_height = (height - tab_height).max(1);
        let body_width = width.max(1);
        MoveWindow(self.body, 0, tab_height, body_width, body_height, 1);
        MoveWindow(self.status, 0, 0, body_width, body_height, 1);
        if let Some(terminal) = self.active_terminal() {
            self.show_terminal(terminal, 0);
        }
        InvalidateRect(self.host, null(), 1);
    }

    unsafe fn show_terminal(&self, terminal: &Terminal, flags: u32) {
        if terminal.alive() {
            let mut rect = RECT::default();
            GetClientRect(self.body, &mut rect);
            SetWindowPos(
                terminal.window,
                null_mut(),
                0,
                0,
                rect.right,
                rect.bottom,
                SWP_NOACTIVATE | SWP_NOZORDER | flags,
            );
        }
    }

    unsafe fn set_status(&self, text: &str) {
        SetWindowTextW(self.status, wide(text).as_ptr());
        InvalidateRect(self.status, null(), 0);
    }

    unsafe fn update_status(&self) {
        if !self.preview {
            let status = if self.waiting_since.is_some() {
                "正在打开 Git Bash…"
            } else {
                "点击 + 选择目录，或从外部打开 Git Bash。"
            };
            self.set_status(status);
            ShowWindow(
                self.status,
                if self.active_terminal().is_some() {
                    SW_HIDE
                } else {
                    SW_SHOWNA
                },
            );
            EnableWindow(self.save_button, self.active.is_some().into());
        }
    }

    unsafe fn write_tab(&self, index: usize, operation: u32) {
        let tab = &self.entries[index];
        let mut label = if tab.needs_attention {
            wide(&format!("* {}", tab.name))
        } else {
            wide(&tab.name)
        };
        let item = TCITEMW {
            mask: TCIF_TEXT,
            pszText: label.as_mut_ptr(),
            ..zeroed()
        };
        SendMessageW(self.tabs, operation, index, &item as *const _ as LPARAM);
    }

    unsafe fn rebuild_tabs(&self) {
        SendMessageW(self.tabs, TCM_DELETEALLITEMS, 0, 0);
        for index in 0..self.entries.len() {
            self.write_tab(index, TCM_INSERTITEMW);
        }
        SendMessageW(
            self.tabs,
            TCM_SETCURSEL,
            self.active.unwrap_or(usize::MAX),
            0,
        );
        style_tab_scroller(self.tabs);
    }

    fn active_terminal(&self) -> Option<&Terminal> {
        self.entries.get(self.active?)?.terminal.as_ref()
    }

    unsafe fn reveal(&mut self, flags: u32) {
        if let Some(index) = self.active {
            if self.entries[index].needs_attention {
                self.entries[index].needs_attention = false;
                self.write_tab(index, TCM_SETITEMW);
                InvalidateRect(self.tabs, null(), 0);
                PostMessageW(self.host, LAYOUT, 0, 0);
            }
        }
        self.update_status();
        self.update_favorite_button();
        SendMessageW(
            self.tabs,
            TCM_SETCURSEL,
            self.active.unwrap_or(usize::MAX),
            0,
        );
        if let Some(terminal) = self.active_terminal() {
            self.show_terminal(terminal, SWP_SHOWWINDOW | flags);
        }
    }

    unsafe fn focus_tab(&self) {
        if let Some(terminal) = self.active_terminal() {
            if terminal.alive() && GetForegroundWindow() == self.host {
                SetFocus(terminal.window);
            }
        }
    }

    unsafe fn select(&mut self, index: usize) {
        if index >= self.entries.len() || self.active == Some(index) {
            return;
        }
        if let Some(terminal) = self.active_terminal() {
            if terminal.alive() {
                ShowWindow(terminal.window, SW_HIDE);
            }
        }
        self.refresh_commands();
        self.active = Some(index);
        self.update_polling();
        self.reveal(0);
    }

    /// Only a command left running in a background tab can still need a marker.
    /// Every tab switch takes its own snapshot, so nothing else needs polling.
    unsafe fn update_polling(&mut self) {
        let needed = self.entries.iter().enumerate().any(|(index, tab)| {
            tab.busy && !tab.needs_attention && self.active != Some(index)
        });
        if needed != self.polling {
            self.polling = needed;
            if needed {
                SetTimer(self.host, COMMAND_TIMER, 500, None);
            } else {
                KillTimer(self.host, COMMAND_TIMER);
            }
        }
    }

    unsafe fn refresh_commands(&mut self) {
        if self.preview || self.entries.is_empty() {
            return;
        }
        let Some(shells) = terminal::shells_with_commands() else {
            return;
        };
        let mut changed = false;
        for (index, tab) in self.entries.iter_mut().enumerate() {
            let Some(terminal) = tab.terminal.as_ref() else {
                continue;
            };
            let Some(&running) = shells.get(&terminal.pid) else {
                continue;
            };
            if tab.busy && !running && self.active != Some(index) && !tab.needs_attention {
                tab.needs_attention = true;
                changed = true;
            }
            tab.busy = running;
        }
        self.update_polling();
        if changed {
            for index in 0..self.entries.len() {
                if self.entries[index].needs_attention {
                    self.write_tab(index, TCM_SETITEMW);
                }
            }
            InvalidateRect(self.tabs, null(), 0);
            PostMessageW(self.host, LAYOUT, 0, 0);
        }
    }

    unsafe fn capture(&mut self, window: HWND) {
        let was_foreground = GetForegroundWindow() == window;
        if let Some(terminal) = Terminal::attach(window, self.body) {
            self.refresh_commands();
            if let Some(previous) = self.active_terminal() {
                if previous.alive() {
                    ShowWindow(previous.window, SW_HIDE);
                }
            }
            self.launcher
                .get_or_insert_with(|| terminal.launcher.clone());
            self.entries.push(Tab {
                name: terminal.name.clone(),
                terminal: Some(terminal),
                busy: false,
                needs_attention: false,
            });
            let index = self.entries.len() - 1;
            self.active = Some(index);
            self.write_tab(index, TCM_INSERTITEMW);
            self.update_polling();
            self.waiting_since = None;
            KillTimer(self.host, LAUNCH_TIMER);
            self.layout();
            self.reveal(SWP_FRAMECHANGED);
            if was_foreground {
                if IsIconic(self.host) != 0 {
                    ShowWindow(self.host, SW_RESTORE);
                }
                SetForegroundWindow(self.host);
            }
            self.focus_tab();
        }
    }

    unsafe fn prune(&mut self) {
        for index in (0..self.entries.len()).rev() {
            if self.entries[index]
                .terminal
                .as_ref()
                .is_some_and(|terminal| !terminal.alive())
            {
                self.remove(index);
            }
        }
    }

    unsafe fn remove(&mut self, index: usize) {
        self.entries.remove(index);
        SendMessageW(self.tabs, TCM_DELETEITEM, index, 0);
        PostMessageW(self.host, LAYOUT, 0, 0);
        self.active = match self.active {
            Some(_) if self.entries.is_empty() => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => Some(active.min(self.entries.len() - 1)),
            active => active,
        };
        self.update_polling();
        self.reveal(0);
        self.focus_tab();
    }

    unsafe fn scan(&mut self) {
        self.prune();
        let mut windows: Vec<HWND> = Vec::new();
        EnumWindows(
            Some(collect_terminals),
            (&mut windows as *mut Vec<HWND>) as LPARAM,
        );
        for window in windows.into_iter().rev() {
            self.capture(window);
        }
    }

    unsafe fn close_all(&self) {
        for terminal in self.entries.iter().filter_map(|tab| tab.terminal.as_ref()) {
            terminal.close();
        }
    }

    unsafe fn move_tab(&mut self, from: usize, to: usize) {
        if from == to || from >= self.entries.len() || to >= self.entries.len() {
            return;
        }
        let active_window = self.active;
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.active = active_window.map(|index| {
            if index == from {
                to
            } else if from < index && index <= to {
                index - 1
            } else if to <= index && index < from {
                index + 1
            } else {
                index
            }
        });
        debug_assert!(self.active.is_some_and(|index| index < self.entries.len()));
        self.rebuild_tabs();
    }

    unsafe fn close_tab(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        if let Some(terminal) = &entry.terminal {
            terminal.close();
        } else {
            self.remove(index);
            EnableWindow(self.save_button, self.active.is_some().into());
        }
    }

    unsafe fn tab_menu(&mut self, index: usize, position: POINT) {
        let Some(entry) = self.entries.get_mut(index) else {
            return;
        };
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, 1, wide("重命名…").as_ptr());
        let reopen = entry.terminal.as_ref().and_then(|terminal| {
            let current_dpi = GetDpiForWindow(terminal.window);
            let monitor_dpi = GetDpiForWindow(self.host);
            if current_dpi == 0 || monitor_dpi == 0 || current_dpi == monitor_dpi {
                return None;
            }
            let path = terminal.directory.clone()?;
            let label = format!(
                "按当前缩放新开同目录（{}% → {}%）",
                (current_dpi * 100 + 48) / 96,
                (monitor_dpi * 100 + 48) / 96,
            );
            AppendMenuW(menu, MF_STRING, 2, wide(&label).as_ptr());
            Some(path)
        });
        let command = popup(self.host, menu, position);
        DestroyMenu(menu);
        if command == 1 {
            if let Some(name) = dialogs::rename(self.host, &entry.name, "重命名标签") {
                entry.name = name;
                self.write_tab(index, TCM_SETITEMW);
                self.update_favorite_button();
                PostMessageW(self.host, LAYOUT, 0, 0);
            }
        } else if command == 2 {
            if let Some(path) = reopen {
                self.launch(&path);
            }
        }
    }

    unsafe fn launch(&mut self, path: &Path) {
        if self.preview {
            let index = self.entries.len();
            self.entries.push(Tab {
                name: terminal::directory_name(path),
                terminal: None,
                busy: false,
                needs_attention: false,
            });
            self.write_tab(index, TCM_INSERTITEMW);
            self.layout();
            self.select(index);
            return;
        }
        let Some(launcher) = self.launcher.clone().or_else(terminal::find_launcher) else {
            error(self.host, "找不到 Git for Windows 的 git-bash.exe。");
            return;
        };
        if let Err(failure) = terminal::launch(&launcher, path) {
            error(self.host, &format!("无法打开 Git Bash\n{failure}"));
            return;
        }
        self.launcher = Some(launcher);
        self.waiting_since = Some(Instant::now());
        SetTimer(self.host, LAUNCH_TIMER, 250, None);
        self.update_status();
    }

    unsafe fn new_tab(&mut self) {
        if self.preview {
            self.launch(Path::new("新标签"));
        } else if let Some(path) = dialogs::directory(self.host) {
            self.launch(&path);
        }
    }

    unsafe fn store_favorites(&mut self, entries: Vec<Favorite>) -> bool {
        if !self.preview {
            let Some(file) = &self.favorites_file else {
                error(
                    self.host,
                    "收藏文件无法读取。请检查本机配置目录后重启 BashTab。",
                );
                return false;
            };
            if let Err(failure) = favorites::save(file, &entries) {
                error(self.host, &format!("无法保存收藏\n{failure}"));
                return false;
            }
        }
        self.favorites = entries;
        self.update_favorite_button();
        true
    }

    fn tab_directory<'a>(&self, tab: &'a Tab) -> Option<&'a Path> {
        if self.preview {
            Some(Path::new(&tab.name))
        } else {
            tab.terminal.as_ref()?.directory.as_deref()
        }
    }

    unsafe fn update_favorite_button(&self) {
        let saved = self
            .active
            .and_then(|index| self.entries.get(index))
            .and_then(|tab| self.tab_directory(tab))
            .is_some_and(|directory| {
                self.favorites
                    .iter()
                    .any(|item| item.directory == directory)
            });
        if CURRENT_FAVORITE.replace(saved) != saved {
            InvalidateRect(self.save_button, null(), 0);
        }
    }

    unsafe fn save_tab(&mut self, toggle: bool) {
        let Some(tab) = self.active.and_then(|index| self.entries.get(index)) else {
            return;
        };
        let Some(directory) = self.tab_directory(tab).map(Path::to_owned) else {
            error(self.host, "无法获取这个 Git Bash 窗口的启动目录。");
            return;
        };
        let mut entries = self.favorites.clone();
        if entries.iter().any(|item| item.directory == directory) {
            if !toggle {
                self.focus_tab();
                return;
            }
            entries.retain(|item| item.directory != directory);
        } else {
            entries.push(Favorite {
                name: tab.name.replace(['\t', '\r', '\n'], " "),
                directory,
            });
        }
        self.store_favorites(entries);
        self.focus_tab();
    }

    unsafe fn open_favorite(&mut self, index: usize) {
        if let Some(item) = self.favorites.get(index) {
            self.launch(&item.directory.clone());
        }
    }

    /// Each move or delete in the dialog is saved immediately.
    unsafe fn manage_favorites(&mut self) {
        let entries = self.favorites.clone();
        dialogs::manage_favorites(self.host, entries, &mut |entries| {
            self.store_favorites(entries.to_vec())
        });
        self.focus_tab();
    }

    unsafe fn favorites_menu(&mut self) {
        let menu = CreatePopupMenu();
        if self.favorites.is_empty() {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide("暂无收藏").as_ptr());
        } else {
            for (index, item) in self.favorites.iter().enumerate() {
                let label = wide(&menu_text(&item.name));
                AppendMenuW(menu, MF_STRING, index + 1, label.as_ptr());
            }
        }
        let mut rect = RECT::default();
        GetWindowRect(self.folder_button, &mut rect);
        let command = popup(
            self.host,
            menu,
            POINT {
                x: rect.left,
                y: rect.bottom,
            },
        );
        DestroyMenu(menu);
        if command > 0 {
            self.open_favorite(command - 1);
        }
    }
}

fn menu_text(text: &str) -> String {
    text.replace('&', "&&")
}

unsafe fn popup(owner: HWND, menu: HMENU, position: POINT) -> usize {
    TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
        position.x,
        position.y,
        0,
        owner,
        null(),
    ) as usize
}

pub unsafe fn control(parent: HWND, class: &str, text: &str, style: u32, id: usize) -> HWND {
    let hwnd = CreateWindowExW(
        0,
        wide(class).as_ptr(),
        wide(text).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        0,
        0,
        0,
        0,
        parent,
        id as HMENU,
        GetModuleHandleW(null()),
        null(),
    );
    let host = HOST.get();
    let control_font = if parent == host || GetAncestor(parent, GA_PARENT) == host {
        font()
    } else {
        GetStockObject(DEFAULT_GUI_FONT)
    };
    SendMessageW(hwnd, WM_SETFONT, control_font as WPARAM, 0);
    hwnd
}

pub(crate) fn scale(value: i32) -> i32 {
    (value * DPI.get() as i32 + 48) / 96
}

unsafe fn make_font() -> HFONT {
    CreateFontW(
        -scale(12),
        0,
        0,
        0,
        FW_NORMAL as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        wide("Microsoft YaHei UI").as_ptr(),
    )
}

unsafe fn size_tabs(tabs: HWND) {
    SendMessageW(
        tabs,
        TCM_SETPADDING,
        0,
        (scale(23) | (scale(4) << 16)) as LPARAM,
    );
    SendMessageW(
        tabs,
        TCM_SETITEMSIZE,
        0,
        (scale(MIN_TAB_WIDTH) | (scale(TAB_HEIGHT) << 16)) as LPARAM,
    );
    SendMessageW(tabs, TCM_SETMINTABWIDTH, 0, scale(MIN_TAB_WIDTH) as LPARAM);
}

pub(crate) unsafe fn font() -> HFONT {
    let font = UI_FONT.get();
    if font.is_null() {
        GetStockObject(DEFAULT_GUI_FONT)
    } else {
        font
    }
}

pub(crate) unsafe fn fill(dc: HDC, bounds: &RECT, color: COLORREF) {
    SetDCBrushColor(dc, color);
    FillRect(dc, bounds, GetStockObject(DC_BRUSH));
}

pub(crate) unsafe fn pill(dc: HDC, bounds: &RECT, color: COLORREF, outline: COLORREF) {
    let old_brush = SelectObject(dc, GetStockObject(DC_BRUSH));
    let old_pen = SelectObject(dc, GetStockObject(DC_PEN));
    SetDCBrushColor(dc, color);
    SetDCPenColor(dc, outline);
    RoundRect(
        dc,
        bounds.left,
        bounds.top,
        bounds.right,
        bounds.bottom,
        scale(6),
        scale(6),
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
}

pub(crate) unsafe fn draw_label(
    dc: HDC,
    label: &[u16],
    bounds: &mut RECT,
    color: COLORREF,
    align: u32,
) {
    let old_font = SelectObject(dc, font());
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, color);
    DrawTextW(
        dc,
        label.as_ptr(),
        -1,
        bounds,
        align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(dc, old_font);
}

pub(crate) unsafe fn draw_button(item: &DRAWITEMSTRUCT) {
    let dc = item.hDC;
    let mut bounds = RECT::default();
    GetClientRect(item.hwndItem, &mut bounds);
    fill(dc, &bounds, CHROME);
    let disabled = item.itemState & ODS_DISABLED != 0;
    let pressed = item.itemState & ODS_SELECTED != 0;
    let background = if disabled {
        PANEL
    } else if pressed {
        SELECTED
    } else {
        SURFACE
    };
    let outline = if item.itemState & ODS_FOCUS != 0 {
        FOCUS
    } else if pressed {
        SELECTED_BORDER
    } else {
        BORDER
    };
    pill(dc, &bounds, background, outline);
    let color = if disabled { MUTED } else { INK };
    if item.CtlID as usize == SAVE {
        let saved = CURRENT_FAVORITE.get();
        let x = (bounds.left + bounds.right) / 2 - scale(8);
        let y = (bounds.top + bounds.bottom) / 2 - scale(8);
        let points = [
            (8, 2),
            (10, 6),
            (15, 7),
            (11, 10),
            (12, 15),
            (8, 12),
            (4, 15),
            (5, 10),
            (1, 7),
            (6, 6),
        ]
        .map(|(dx, dy)| POINT {
            x: x + scale(dx),
            y: y + scale(dy),
        });
        let brush = SelectObject(
            dc,
            GetStockObject(if saved { DC_BRUSH } else { NULL_BRUSH }),
        );
        let pen = SelectObject(dc, GetStockObject(DC_PEN));
        SetDCBrushColor(dc, 0);
        SetDCPenColor(dc, if saved { 0 } else { color });
        Polygon(dc, points.as_ptr(), points.len() as i32);
        SelectObject(dc, pen);
        SelectObject(dc, brush);
        return;
    }
    let paths: &[&[(i32, i32)]] = match item.CtlID as usize {
        NEW => &[&[(4, 8), (12, 8)], &[(8, 4), (8, 12)]],
        FAVORITES => &[&[(1, 13), (1, 3), (6, 3), (8, 5), (15, 5), (15, 13), (1, 13)]],
        MANAGE => &[&[(3, 4), (13, 4)], &[(3, 8), (13, 8)], &[(3, 12), (13, 12)]],
        _ => &[],
    };
    if !paths.is_empty() {
        draw_icon(dc, &bounds, color, paths);
        return;
    }
    let mut text = [0; 260];
    let len = GetWindowTextW(item.hwndItem, text.as_mut_ptr(), text.len() as i32);
    // Icon buttons elsewhere keep their caption as the accessible name.
    let paths: &[&[(i32, i32)]] =
        match String::from_utf16_lossy(&text[..len.max(0) as usize]).as_str() {
            "上移" => &[&[(8, 13), (8, 3)], &[(4, 7), (8, 3), (12, 7)]],
            "下移" => &[&[(8, 3), (8, 13)], &[(4, 9), (8, 13), (12, 9)]],
            "删除" => &[
                &[(3, 4), (14, 4)],
                &[(6, 4), (6, 2), (10, 2), (10, 4)],
                &[(4, 4), (5, 14), (11, 14), (12, 4)],
                &[(7, 7), (7, 12)],
                &[(9, 7), (9, 12)],
            ],
            _ => &[],
        };
    if !paths.is_empty() {
        draw_icon(dc, &bounds, color, paths);
        return;
    }
    bounds.left += scale(5);
    bounds.right -= scale(5);
    draw_label(dc, &text, &mut bounds, color, DT_CENTER);
}

unsafe fn paint_tabs(tabs: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let dc = BeginPaint(tabs, &mut paint);
    fill(dc, &paint.rcPaint, CHROME);
    let count = SendMessageW(tabs, TCM_GETITEMCOUNT, 0, 0);
    let selected = SendMessageW(tabs, TCM_GETCURSEL, 0, 0);
    let right = tab_view_right(tabs);
    for index in 0..count {
        let Some(mut bounds) = tab_rect(tabs, index as usize) else {
            continue;
        };
        if bounds.right <= paint.rcPaint.left || bounds.left >= paint.rcPaint.right {
            continue;
        }
        let active = index == selected;
        let focused = active && GetFocus() == tabs;
        let background = if active { SELECTED } else { SURFACE };
        let outline = if focused {
            FOCUS
        } else if active {
            SELECTED_BORDER
        } else {
            BORDER
        };
        let square_base = RECT {
            top: bounds.bottom - scale(4),
            ..bounds
        };
        pill(dc, &bounds, background, outline);
        fill(dc, &square_base, outline);
        fill(
            dc,
            &RECT {
                left: square_base.left + 1,
                right: square_base.right - 1,
                bottom: square_base.bottom - 1,
                ..square_base
            },
            background,
        );
        let mut label = [0; 260];
        let mut item = TCITEMW {
            mask: TCIF_TEXT,
            pszText: label.as_mut_ptr(),
            cchTextMax: label.len() as i32,
            ..zeroed()
        };
        SendMessageW(
            tabs,
            TCM_GETITEMW,
            index as usize,
            (&mut item as *mut TCITEMW) as LPARAM,
        );
        let close = close_rect(&bounds);
        if close.left >= 0 && close.right <= right {
            draw_close(dc, &close, CLOSE_HOVER.get() == Some(index as usize));
        }
        bounds.left += scale(8);
        bounds.right = close.left - scale(3);
        draw_label(dc, &label, &mut bounds, HEADING, DT_LEFT);
    }
    EndPaint(tabs, &paint);
}

unsafe fn tab_rect(tabs: HWND, index: usize) -> Option<RECT> {
    let mut bounds = RECT::default();
    if SendMessageW(
        tabs,
        TCM_GETITEMRECT,
        index,
        (&mut bounds as *mut RECT) as LPARAM,
    ) == 0
    {
        return None;
    }
    bounds.top = 0;
    bounds.bottom = scale(TAB_HEIGHT);
    if index == 0 {
        bounds.left = bounds.left.min(0);
    }
    Some(bounds)
}

fn close_rect(tab: &RECT) -> RECT {
    let right = tab.right - scale(3);
    RECT {
        left: right - scale(18),
        top: scale(3),
        right,
        bottom: scale(TAB_HEIGHT - 3),
    }
}

unsafe fn draw_close(dc: HDC, bounds: &RECT, hovered: bool) {
    if hovered {
        pill(dc, bounds, CLOSE_HOT, CLOSE_HOT);
    }
    draw_icon(
        dc,
        bounds,
        if hovered { SURFACE } else { MUTED },
        &[&[(5, 5), (11, 11)], &[(5, 11), (11, 5)]],
    );
}

unsafe fn draw_icon(dc: HDC, bounds: &RECT, color: COLORREF, paths: &[&[(i32, i32)]]) {
    let pen = CreatePen(PS_SOLID, scale(1), color);
    let old_pen = SelectObject(dc, pen);
    let x = (bounds.left + bounds.right) / 2 - scale(8);
    let y = (bounds.top + bounds.bottom) / 2 - scale(8);
    for path in paths {
        let mut points = path.iter().map(|&(dx, dy)| POINT {
            x: x + scale(dx),
            y: y + scale(dy),
        });
        if let Some(start) = points.next() {
            MoveToEx(dc, start.x, start.y, null_mut());
            for point in points {
                LineTo(dc, point.x, point.y);
            }
        }
    }
    SelectObject(dc, old_pen);
    DeleteObject(pen);
}

unsafe fn tab_scroller(tabs: HWND) -> HWND {
    FindWindowExW(tabs, null_mut(), UPDOWN_CLASSW, null())
}

unsafe fn tab_view_right(tabs: HWND) -> i32 {
    let scroller = tab_scroller(tabs);
    let mut bounds = RECT::default();
    if !scroller.is_null() && IsWindowVisible(scroller) != 0 {
        GetWindowRect(scroller, &mut bounds);
        let mut edge = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        ScreenToClient(tabs, &mut edge);
        edge.x
    } else {
        GetClientRect(tabs, &mut bounds);
        bounds.right
    }
}

unsafe fn style_tab_scroller(tabs: HWND) {
    let scroller = tab_scroller(tabs);
    if !scroller.is_null() {
        SetWindowSubclass(scroller, Some(tab_scroller_proc), 0, tabs as usize);
        let mut bounds = RECT::default();
        GetWindowRect(scroller, &mut bounds);
        let mut pos = POINT {
            x: bounds.left,
            y: bounds.top,
        };
        ScreenToClient(tabs, &mut pos);
        if pos.y != 0 || bounds.bottom - bounds.top != scale(TAB_HEIGHT) {
            SetWindowPos(
                scroller,
                null_mut(),
                pos.x,
                0,
                bounds.right - bounds.left,
                scale(TAB_HEIGHT),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

unsafe extern "system" fn tab_scroller_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => return 1,
        WM_WINDOWPOSCHANGING => {
            let pos = &mut *(lparam as *mut WINDOWPOS);
            pos.y = 0;
            pos.cy = scale(TAB_HEIGHT);
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut bounds = RECT::default();
            GetClientRect(hwnd, &mut bounds);
            fill(dc, &bounds, CHROME);
            let mid = bounds.right / 2;
            let left = RECT {
                right: mid - 1,
                ..bounds
            };
            let right = RECT {
                left: mid + 1,
                ..bounds
            };
            pill(dc, &left, SURFACE, BORDER);
            pill(dc, &right, SURFACE, BORDER);
            draw_icon(dc, &left, INK, &[&[(10, 4), (6, 8), (10, 12)]]);
            draw_icon(dc, &right, INK, &[&[(6, 4), (10, 8), (6, 12)]]);
            EndPaint(hwnd, &paint);
            return 0;
        }
        _ => {}
    }
    DefSubclassProc(hwnd, message, wparam, lparam)
}

unsafe extern "system" fn status_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    preview: usize,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut bounds = RECT::default();
            GetClientRect(hwnd, &mut bounds);
            fill(dc, &paint.rcPaint, SURFACE);
            let mut label = [0; 256];
            GetWindowTextW(hwnd, label.as_mut_ptr(), label.len() as i32);
            let prompt = preview != 0 && label.starts_with(&[77, 73, 78, 71, 87]);
            bounds.left += scale(20);
            bounds.right -= scale(20);
            if prompt {
                bounds.top = scale(12);
                bounds.bottom = scale(40);
            }
            draw_label(
                dc,
                &label,
                &mut bounds,
                if prompt { HEADING } else { MUTED },
                if prompt { DT_LEFT } else { DT_CENTER },
            );
            EndPaint(hwnd, &paint);
            0
        }
        _ => DefSubclassProc(hwnd, message, wparam, lparam),
    }
}

unsafe extern "system" fn collect_terminals(
    window: HWND,
    lparam: LPARAM,
) -> windows_sys::core::BOOL {
    if terminal::is_mintty_window(window) {
        (&mut *(lparam as *mut Vec<HWND>)).push(window);
    }
    1
}

/// The hook sees every key typed in Windows, so keep it only while BashTab is active.
unsafe fn watch_keyboard(active: bool) {
    if active && KEYBOARD.get().is_null() && !PREVIEW.get() {
        KEYBOARD.set(SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(key_event),
            GetModuleHandleW(null()),
            0,
        ));
    } else if !active {
        let hook = KEYBOARD.replace(null_mut());
        if !hook.is_null() {
            UnhookWindowsHookEx(hook);
        }
        D_HELD.set(false);
    }
}

pub(crate) unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if window.is_null() || object != OBJID_WINDOW || child != 0 {
        return;
    }
    if event == EVENT_OBJECT_SHOW && terminal::is_mintty_window(window) {
        PostMessageW(HOST.get(), WINDOW_CHANGED, window as WPARAM, 0);
    } else if event == EVENT_OBJECT_DESTROY {
        APP.with(|slot| {
            let tracked = slot.try_borrow().map_or(true, |app| {
                app.as_ref().is_some_and(|app| {
                    app.entries.iter().any(|tab| {
                        tab.terminal
                            .as_ref()
                            .is_some_and(|terminal| terminal.window == window)
                    })
                })
            });
            if tracked {
                PostMessageW(HOST.get(), WINDOW_CHANGED, 0, 1);
            }
        });
    }
}

unsafe extern "system" fn key_event(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode == u32::from(b'D') {
        if D_HELD.get() {
            if wparam as u32 == WM_KEYUP || wparam as u32 == WM_SYSKEYUP {
                D_HELD.set(false);
            }
            return 1;
        }
        let host = HOST.get();
        if wparam as u32 == WM_KEYDOWN
            && GetForegroundWindow() == host
            && GetAsyncKeyState(VK_CONTROL as i32) < 0
            && [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                .into_iter()
                .all(|key| GetAsyncKeyState(key as i32) >= 0)
        {
            let has_tab = APP.with(|slot| {
                slot.try_borrow().ok().is_some_and(|app| {
                    app.as_ref()
                        .is_some_and(|app| app.active_terminal().is_some())
                })
            });
            if has_tab && PostMessageW(host, SAVE_TAB, 0, 0) != 0 {
                D_HELD.set(true);
                return 1;
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

fn point_from_param(value: LPARAM) -> POINT {
    POINT {
        x: value as i16 as i32,
        y: (value >> 16) as i16 as i32,
    }
}

unsafe fn hit_tab(tabs: HWND, point: POINT) -> Option<usize> {
    let mut hit = TCHITTESTINFO {
        pt: point,
        flags: 0,
    };
    let index = SendMessageW(
        tabs,
        TCM_HITTEST,
        0,
        (&mut hit as *mut TCHITTESTINFO) as LPARAM,
    );
    usize::try_from(index).ok()
}

unsafe fn hit_close(tabs: HWND, point: POINT) -> Option<usize> {
    let count = SendMessageW(tabs, TCM_GETITEMCOUNT, 0, 0) as usize;
    let right = tab_view_right(tabs);
    (0..count).find(|&index| {
        tab_rect(tabs, index).is_some_and(|tab| {
            let close = close_rect(&tab);
            close.left >= 0 && close.right <= right && PtInRect(&close, point) != 0
        })
    })
}

unsafe extern "system" fn tab_proc(
    tabs: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let host = data as HWND;
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            paint_tabs(tabs);
            return 0;
        }
        WM_LBUTTONDOWN => {
            let point = point_from_param(lparam);
            if let Some(index) = hit_close(tabs, point) {
                CLOSE_PRESSED.set(Some(index));
                SetCapture(tabs);
                return 0;
            }
            let tab = hit_tab(tabs, point);
            let result = DefSubclassProc(tabs, message, wparam, lparam);
            if let Some(index) = tab {
                DRAG.set(Some((index, point)));
                SetCapture(tabs);
            }
            return result;
        }
        WM_LBUTTONUP => {
            if let Some(index) = CLOSE_PRESSED.take() {
                let over_close = hit_close(tabs, point_from_param(lparam)) == Some(index);
                if GetCapture() == tabs {
                    ReleaseCapture();
                }
                if over_close {
                    PostMessageW(host, CLOSE_TAB, index, 0);
                }
                return 0;
            }
            if let Some((from, start)) = DRAG.take() {
                let point = point_from_param(lparam);
                if let Some(to) = hit_tab(tabs, point).filter(|_| dragged(start, point)) {
                    PostMessageW(host, MOVE_TAB, from, to as LPARAM);
                }
                if GetCapture() == tabs {
                    ReleaseCapture();
                }
                PostMessageW(host, FOCUS_TAB, 0, 0);
            }
        }
        WM_SETCURSOR if MOVING_TAB.get() => {
            SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
            return 1;
        }
        WM_MOUSEMOVE => {
            let point = point_from_param(lparam);
            let moving =
                MOVING_TAB.get() || DRAG.get().is_some_and(|(_, start)| dragged(start, point));
            let hover = if moving {
                MOVING_TAB.set(true);
                SetCursor(LoadCursorW(null_mut(), IDC_SIZEALL));
                None
            } else {
                hit_close(tabs, point)
            };
            if CLOSE_HOVER.replace(hover) != hover {
                InvalidateRect(tabs, null(), 0);
                if hover.is_some() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: tabs,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
            }
        }
        WM_MOUSELEAVE => {
            if CLOSE_HOVER.take().is_some() {
                InvalidateRect(tabs, null(), 0);
            }
        }
        WM_LBUTTONDBLCLK => {
            let point = point_from_param(lparam);
            if hit_close(tabs, point).is_some() {
                return 0;
            }
            if let Some(index) = hit_tab(tabs, point) {
                PostMessageW(host, CLOSE_TAB, index, 0);
                return 0;
            }
        }
        WM_MBUTTONUP => {
            let point = point_from_param(lparam);
            let count = SendMessageW(tabs, TCM_GETITEMCOUNT, 0, 0) as usize;
            if let Some(index) = (0..count).find(|&index| {
                tab_rect(tabs, index).is_some_and(|bounds| PtInRect(&bounds, point) != 0)
            }) {
                PostMessageW(host, CLOSE_TAB, index, 0);
                return 0;
            }
        }
        WM_KEYDOWN if wparam == VK_DELETE as usize => {
            if let Ok(index) = usize::try_from(SendMessageW(tabs, TCM_GETCURSEL, 0, 0)) {
                PostMessageW(host, CLOSE_TAB, index, 0);
                return 0;
            }
        }
        WM_CONTEXTMENU => {
            let screen = if lparam == -1 {
                window_bottom_left(tabs)
            } else {
                point_from_param(lparam)
            };
            let mut local = screen;
            ScreenToClient(tabs, &mut local);
            let index = if lparam == -1 {
                usize::try_from(SendMessageW(tabs, TCM_GETCURSEL, 0, 0)).ok()
            } else {
                hit_tab(tabs, local)
            };
            if let Some(index) = index {
                let position =
                    (screen.x as u16 as u32 | ((screen.y as u16 as u32) << 16)) as LPARAM;
                PostMessageW(host, TAB_MENU, index, position);
                return 0;
            }
        }
        WM_CAPTURECHANGED => {
            if MOVING_TAB.replace(false) {
                SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
            }
            DRAG.set(None);
            CLOSE_PRESSED.set(None);
        }
        TCM_INSERTITEMW | TCM_DELETEITEM | TCM_DELETEALLITEMS => {
            CLOSE_HOVER.set(None);
            if CLOSE_PRESSED.take().is_some() && GetCapture() == tabs {
                ReleaseCapture();
            }
        }
        _ => {}
    }
    DefSubclassProc(tabs, message, wparam, lparam)
}

unsafe fn dragged(start: POINT, end: POINT) -> bool {
    (end.x - start.x).abs() >= GetSystemMetricsForDpi(SM_CXDRAG, DPI.get())
        || (end.y - start.y).abs() >= GetSystemMetricsForDpi(SM_CYDRAG, DPI.get())
}

unsafe fn window_bottom_left(window: HWND) -> POINT {
    let mut rect = RECT::default();
    GetWindowRect(window, &mut rect);
    POINT {
        x: rect.left,
        y: rect.bottom,
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_ERASEBKGND => {
            let dc = wparam as HDC;
            let mut bounds = RECT::default();
            GetClientRect(hwnd, &mut bounds);
            fill(dc, &bounds, CHROME);
            return 1;
        }
        WM_CTLCOLORSTATIC => {
            SetDCBrushColor(wparam as HDC, SURFACE);
            return GetStockObject(DC_BRUSH) as LRESULT;
        }
        WM_DRAWITEM => {
            let item = &*(lparam as *const DRAWITEMSTRUCT);
            if item.CtlType == ODT_BUTTON {
                draw_button(item);
                return 1;
            }
        }
        WM_GETMINMAXINFO => {
            let sizes = &mut *(lparam as *mut MINMAXINFO);
            sizes.ptMinTrackSize.x = scale(365);
            sizes.ptMinTrackSize.y = scale(245);
            return 0;
        }
        WM_DPICHANGED => {
            let suggested = &*(lparam as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            PostMessageW(hwnd, LAYOUT, 0, 0);
            return 0;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        WM_ACTIVATE => {
            let active = wparam as u16 != WA_INACTIVE as u16;
            watch_keyboard(active);
            if active {
                PostMessageW(hwnd, FOCUS_TAB, 0, 0);
            }
        }
        WM_SIZE | WM_CLOSE | WM_COMMAND | WM_NOTIFY | WM_TIMER | WINDOW_CHANGED | CLOSE_TAB
        | MOVE_TAB | TAB_MENU | SAVE_TAB | FOCUS_TAB | LAYOUT => {
            return APP.with(|slot| {
                let Ok(mut slot) = slot.try_borrow_mut() else {
                    if message == WINDOW_CHANGED {
                        SetTimer(hwnd, SYNC_TIMER, 100, None);
                    }
                    return 0;
                };
                let Some(app) = slot.as_mut() else {
                    return DefWindowProcW(hwnd, message, wparam, lparam);
                };
                match message {
                    WM_SIZE if wparam != SIZE_MINIMIZED as usize => app.layout(),
                    LAYOUT => app.layout(),
                    WM_CLOSE => {
                        app.close_all();
                        app.entries.clear();
                        DestroyWindow(hwnd);
                    }
                    WM_COMMAND if (wparam >> 16) as u16 == BN_CLICKED as u16 => {
                        match wparam & 0xffff {
                            NEW => app.new_tab(),
                            SAVE => app.save_tab(true),
                            FAVORITES => app.favorites_menu(),
                            MANAGE => app.manage_favorites(),
                            _ => {}
                        }
                    }
                    WM_NOTIFY => {
                        let info = &*(lparam as *const NMHDR);
                        if info.hwndFrom == app.tabs && info.code == TCN_SELCHANGE as u32 {
                            app.select(SendMessageW(app.tabs, TCM_GETCURSEL, 0, 0) as usize);
                        }
                    }
                    WM_TIMER if wparam == SYNC_TIMER => {
                        KillTimer(hwnd, SYNC_TIMER);
                        app.scan();
                    }
                    WM_TIMER if wparam == COMMAND_TIMER => app.refresh_commands(),
                    WM_TIMER if wparam == FALLBACK_TIMER => app.scan(),
                    WM_TIMER if wparam == LAUNCH_TIMER => {
                        app.scan();
                        if app
                            .waiting_since
                            .is_some_and(|start| start.elapsed() >= Duration::from_secs(8))
                        {
                            KillTimer(hwnd, LAUNCH_TIMER);
                            app.waiting_since = None;
                            app.update_status();
                            error(hwnd, "Git Bash 已启动，但未找到可收拢的 mintty 窗口。");
                        }
                    }
                    WINDOW_CHANGED if wparam != 0 => app.capture(wparam as HWND),
                    WINDOW_CHANGED if lparam == 1 => app.prune(),
                    WINDOW_CHANGED => app.scan(),
                    CLOSE_TAB => app.close_tab(wparam),
                    MOVE_TAB => app.move_tab(wparam, lparam as usize),
                    TAB_MENU => app.tab_menu(wparam, point_from_param(lparam)),
                    SAVE_TAB => app.save_tab(false),
                    FOCUS_TAB => app.focus_tab(),
                    _ => {}
                }
                0
            });
        }
        _ => {}
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}
