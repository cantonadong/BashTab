use std::{
    ffi::OsString,
    mem::zeroed,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
    slice,
};

use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{
        Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        Diagnostics::Debug::MessageBeep,
        LibraryLoader::GetModuleHandleW,
        Ole::{OleInitialize, OleUninitialize},
    },
    UI::{
        Controls::{SetScrollInfo, DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETSEL, ODT_BUTTON},
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

use crate::{
    favorites::Favorite,
    ui::{
        control, draw_button, draw_label, fill, font, pill, scale, wide, BORDER, CHROME, FOCUS,
        INK, MUTED, SURFACE,
    },
};

pub unsafe fn directory(owner: HWND) -> Option<PathBuf> {
    if OleInitialize(null()) < 0 {
        return None;
    }
    const IID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
    let mut dialog: *mut FolderDialog = null_mut();
    let result = CoCreateInstance(
        &FileOpenDialog,
        null_mut(),
        CLSCTX_INPROC_SERVER,
        &IID_FILE_OPEN_DIALOG,
        (&mut dialog as *mut *mut FolderDialog).cast(),
    );
    let path = if result >= 0 {
        let methods = &*(*dialog).vtable;
        let mut options = 0;
        let selected = if (methods.get_options)(dialog, &mut options) >= 0
            && (methods.set_options)(dialog, options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM) >= 0
        {
            (methods.set_title)(dialog, wide("选择 Git Bash 的启动目录").as_ptr());
            if (methods.show)(dialog, owner) >= 0 {
                let mut item = null_mut();
                if (methods.get_result)(dialog, &mut item) >= 0 {
                    folder_path(item)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        (methods.release)(dialog);
        selected
    } else {
        None
    };
    OleUninitialize();
    path
}

unsafe fn folder_path(item: *mut ShellItem) -> Option<PathBuf> {
    let methods = &*(*item).vtable;
    let mut path = null_mut();
    let result = (methods.display_name)(item, SIGDN_FILESYSPATH, &mut path);
    (methods.release)(item);
    if result < 0 {
        return None;
    }
    let len = (0..).take_while(|&index| *path.add(index) != 0).count();
    let selected = PathBuf::from(OsString::from_wide(slice::from_raw_parts(path, len)));
    CoTaskMemFree(path.cast());
    Some(selected)
}

#[repr(C)]
struct FolderDialog {
    vtable: *const FolderDialogMethods,
}

#[repr(C)]
struct FolderDialogMethods {
    _query_interface_and_add_ref: [usize; 2],
    release: unsafe extern "system" fn(*mut FolderDialog) -> u32,
    show: unsafe extern "system" fn(*mut FolderDialog, HWND) -> HRESULT,
    _file_types_and_events: [usize; 5],
    set_options: unsafe extern "system" fn(*mut FolderDialog, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(*mut FolderDialog, *mut u32) -> HRESULT,
    _folders_selection_and_file_name: [usize; 6],
    set_title: unsafe extern "system" fn(*mut FolderDialog, PCWSTR) -> HRESULT,
    _set_button_and_file_name_label: [usize; 2],
    get_result: unsafe extern "system" fn(*mut FolderDialog, *mut *mut ShellItem) -> HRESULT,
}

#[repr(C)]
struct ShellItem {
    vtable: *const ShellItemMethods,
}

#[repr(C)]
struct ShellItemMethods {
    _query_interface_and_add_ref: [usize; 2],
    release: unsafe extern "system" fn(*mut ShellItem) -> u32,
    _bind_to_handler_and_get_parent: [usize; 2],
    display_name: unsafe extern "system" fn(*mut ShellItem, SIGDN, *mut PWSTR) -> HRESULT,
}

/// Runs an empty modal dialog; the procedure creates and lays out its own controls.
unsafe fn modal(owner: HWND, procedure: DLGPROC, param: LPARAM) -> isize {
    #[repr(C, align(4))]
    struct Template {
        style: u32,
        ex_style: u32,
        items: u16,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
        menu: u16,
        class: u16,
        title: u16,
    }
    let template = Template {
        style: WS_POPUP
            | WS_CAPTION
            | WS_SYSMENU
            | WS_CLIPCHILDREN
            | DS_MODALFRAME as u32
            | DS_CENTER as u32,
        ex_style: 0,
        items: 0,
        x: 0,
        y: 0,
        width: 224,
        height: 58,
        menu: 0,
        class: 0,
        title: 0,
    };
    DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        (&template as *const Template).cast(),
        owner,
        procedure,
        param,
    )
}

pub unsafe fn rename(owner: HWND, original: &str, title: &str) -> Option<String> {
    let mut data = Rename {
        title,
        text: original.to_owned(),
        chrome: CreateSolidBrush(CHROME),
        surface: CreateSolidBrush(SURFACE),
    };
    let result = modal(
        owner,
        Some(rename_proc),
        (&mut data as *mut Rename) as LPARAM,
    );
    DeleteObject(data.chrome);
    DeleteObject(data.surface);
    (result == IDOK as isize).then_some(data.text)
}

struct Rename<'a> {
    title: &'a str,
    text: String,
    chrome: HBRUSH,
    surface: HBRUSH,
}

// Layout in 96-DPI pixels, matching the main window's 24px controls.
const DIALOG_WIDTH: i32 = 320;
const DIALOG_HEIGHT: i32 = 88;
const MARGIN: i32 = 12;
const FIELD_HEIGHT: i32 = 28;
const BUTTON_WIDTH: i32 = 64;
const BUTTON_HEIGHT: i32 = 24;
const BUTTON_GAP: i32 = 8;

fn field_rect() -> RECT {
    RECT {
        left: scale(MARGIN),
        top: scale(MARGIN),
        right: scale(DIALOG_WIDTH - MARGIN),
        bottom: scale(MARGIN + FIELD_HEIGHT),
    }
}

unsafe fn place_dialog(dialog: HWND, owner: HWND, client_width: i32, client_height: i32) {
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: scale(client_width),
        bottom: scale(client_height),
    };
    AdjustWindowRectExForDpi(
        &mut frame,
        GetWindowLongW(dialog, GWL_STYLE) as u32,
        0,
        GetWindowLongW(dialog, GWL_EXSTYLE) as u32,
        GetDpiForWindow(dialog).max(96),
    );
    let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
    let mut anchor = RECT::default();
    GetWindowRect(dialog, &mut anchor);
    let (mut x, mut y) = (anchor.left, anchor.top);
    if !owner.is_null() && GetWindowRect(owner, &mut anchor) != 0 {
        x = (anchor.left + anchor.right - width) / 2;
        y = (anchor.top + anchor.bottom - height) / 2;
    }
    SetWindowPos(
        dialog,
        null_mut(),
        x,
        y,
        width,
        height,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

unsafe extern "system" fn rename_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    const EDIT: i32 = 200;
    match message {
        WM_INITDIALOG => {
            let data = &*(lparam as *const Rename);
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam);
            SetWindowTextW(dialog, wide(data.title).as_ptr());
            place_dialog(
                dialog,
                GetWindow(dialog, GW_OWNER),
                DIALOG_WIDTH,
                DIALOG_HEIGHT,
            );
            let edit = control(
                dialog,
                "Edit",
                &data.text,
                WS_TABSTOP | ES_AUTOHSCROLL as u32,
                EDIT as usize,
            );
            let ok = control(
                dialog,
                "Button",
                "确定",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                IDOK as usize,
            );
            let cancel = control(
                dialog,
                "Button",
                "取消",
                WS_TABSTOP | BS_OWNERDRAW as u32,
                IDCANCEL as usize,
            );
            for hwnd in [edit, ok, cancel] {
                SendMessageW(hwnd, WM_SETFONT, font() as WPARAM, 0);
            }
            // Borderless edit, vertically centred inside the painted rounded field.
            let field = field_rect();
            let dc = GetDC(edit);
            let old_font = SelectObject(dc, font());
            let mut metrics = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old_font);
            ReleaseDC(edit, dc);
            let text_height = metrics.tmHeight;
            MoveWindow(
                edit,
                field.left + scale(8),
                (field.top + field.bottom - text_height) / 2,
                field.right - field.left - scale(16),
                text_height,
                0,
            );
            SendMessageW(edit, EM_SETLIMITTEXT, 256, 0);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            let top = scale(DIALOG_HEIGHT - MARGIN - BUTTON_HEIGHT);
            let right = scale(DIALOG_WIDTH - MARGIN);
            let (width, height) = (scale(BUTTON_WIDTH), scale(BUTTON_HEIGHT));
            MoveWindow(cancel, right - width, top, width, height, 0);
            MoveWindow(
                ok,
                right - width * 2 - scale(BUTTON_GAP),
                top,
                width,
                height,
                0,
            );
            SendMessageW(dialog, DM_SETDEFID, IDOK as usize, 0);
            SetFocus(edit);
            0
        }
        WM_CTLCOLORDLG => {
            let data = &*(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Rename);
            data.chrome as isize
        }
        WM_CTLCOLOREDIT => {
            let data = &*(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *const Rename);
            SetTextColor(wparam as HDC, INK);
            SetBkColor(wparam as HDC, SURFACE);
            data.surface as isize
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(dialog, &mut paint);
            let focused = GetFocus() == GetDlgItem(dialog, EDIT);
            pill(
                dc,
                &field_rect(),
                SURFACE,
                if focused { FOCUS } else { BORDER },
            );
            EndPaint(dialog, &paint);
            1
        }
        WM_DRAWITEM => {
            let item = &*(lparam as *const DRAWITEMSTRUCT);
            if item.CtlType == ODT_BUTTON {
                draw_button(item);
                return 1;
            }
            0
        }
        WM_COMMAND
            if wparam as u16 as i32 == EDIT
                && matches!((wparam >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) =>
        {
            InvalidateRect(dialog, &field_rect(), 1);
            1
        }
        WM_COMMAND if wparam as u16 as i32 == IDOK => {
            let mut text = [0; 257];
            let len = GetDlgItemTextW(dialog, EDIT, text.as_mut_ptr(), text.len() as i32);
            let text = String::from_utf16_lossy(&text[..len as usize]);
            let text = text.trim();
            if !text.is_empty() && !text.contains(['\t', '\r', '\n']) {
                let data = &mut *(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Rename);
                data.text = text.to_owned();
                EndDialog(dialog, IDOK as isize);
            } else {
                MessageBeep(MB_ICONWARNING);
            }
            1
        }
        WM_CLOSE => {
            EndDialog(dialog, IDCANCEL as isize);
            1
        }
        WM_COMMAND if wparam as u16 as i32 == IDCANCEL => {
            EndDialog(dialog, IDCANCEL as isize);
            1
        }
        _ => 0,
    }
}

/// Lists favorites one per line with 上移 / 下移 / 删除 buttons. Every change is
/// handed to `save` straight away; a failed save leaves the list unchanged.
/// Up to `VISIBLE_ROWS` rows are shown; the rest scroll.
pub unsafe fn manage_favorites(
    owner: HWND,
    entries: Vec<Favorite>,
    save: &mut dyn FnMut(&[Favorite]) -> bool,
) {
    let slots = entries.len().clamp(1, VISIBLE_ROWS);
    let mut data = Manage {
        entries,
        save,
        slots,
        offset: 0,
        scrollbar: null_mut(),
        chrome: CreateSolidBrush(CHROME),
    };
    modal(
        owner,
        Some(manage_proc),
        (&mut data as *mut Manage) as LPARAM,
    );
    DeleteObject(data.chrome);
}

struct Manage<'a> {
    entries: Vec<Favorite>,
    save: &'a mut dyn FnMut(&[Favorite]) -> bool,
    /// Row slots created for the dialog; each holds three real buttons.
    slots: usize,
    /// Index of the favorite shown in the first slot.
    offset: usize,
    scrollbar: HWND,
    chrome: HBRUSH,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Up,
    Down,
    Delete,
}

const ACTIONS: [(Action, &str); 3] = [
    (Action::Up, "上移"),
    (Action::Down, "下移"),
    (Action::Delete, "删除"),
];

const VISIBLE_ROWS: usize = 10;
const MANAGE_WIDTH: i32 = 600;
const ROW_HEIGHT: i32 = 32;
const NAME_WIDTH: i32 = 140;
const ROW_BUTTON_WIDTH: i32 = 28;
const ROW_BUTTON_HEIGHT: i32 = 22;
const ROW_BUTTON_GAP: i32 = 6;
const LIST_INSET: i32 = 3;
const SCROLLBAR_WIDTH: i32 = 14;
const ROW_BUTTON: i32 = 300;

unsafe fn manage_data<'a>(dialog: HWND) -> &'a mut Manage<'a> {
    &mut *(GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Manage)
}

fn button_id(slot: usize, action: usize) -> i32 {
    ROW_BUTTON + (slot * ACTIONS.len() + action) as i32
}

unsafe fn list_field(dialog: HWND) -> RECT {
    let mut client = RECT::default();
    GetClientRect(dialog, &mut client);
    RECT {
        left: client.left + scale(MARGIN),
        top: client.top + scale(MARGIN),
        right: client.right - scale(MARGIN),
        bottom: client.bottom - scale(MARGIN),
    }
}

/// The area rows occupy, inside the field and left of the scrollbar.
unsafe fn rows_area(dialog: HWND) -> RECT {
    let field = list_field(dialog);
    let inset = scale(LIST_INSET);
    let scrollbar = if manage_data(dialog).entries.len() > VISIBLE_ROWS
        || !manage_data(dialog).scrollbar.is_null()
    {
        scale(SCROLLBAR_WIDTH)
    } else {
        0
    };
    RECT {
        left: field.left + inset,
        top: field.top + inset,
        right: field.right - inset - scrollbar,
        bottom: field.bottom - inset,
    }
}

unsafe fn slot_rect(dialog: HWND, slot: usize) -> RECT {
    let area = rows_area(dialog);
    let top = area.top + slot as i32 * scale(ROW_HEIGHT);
    RECT {
        top,
        bottom: top + scale(ROW_HEIGHT),
        ..area
    }
}

fn action_rects(row: &RECT) -> [RECT; 3] {
    let (width, height, gap) = (
        scale(ROW_BUTTON_WIDTH),
        scale(ROW_BUTTON_HEIGHT),
        scale(ROW_BUTTON_GAP),
    );
    let top = (row.top + row.bottom - height) / 2;
    let right = row.right - scale(6);
    let mut rects = [RECT::default(); 3];
    for (index, bounds) in rects.iter_mut().enumerate() {
        let right = right - (2 - index as i32) * (width + gap);
        *bounds = RECT {
            left: right - width,
            top,
            right,
            bottom: top + height,
        };
    }
    rects
}

fn action_enabled(action: Action, index: usize, count: usize) -> bool {
    match action {
        Action::Up => index > 0,
        Action::Down => index + 1 < count,
        Action::Delete => true,
    }
}

/// Re-binds the row slots to the favorites at the current scroll offset.
unsafe fn refresh(dialog: HWND) {
    let data = manage_data(dialog);
    let count = data.entries.len();
    data.offset = data.offset.min(count.saturating_sub(data.slots));
    for slot in 0..data.slots {
        let index = data.offset + slot;
        for (action_index, (action, _)) in ACTIONS.iter().enumerate() {
            let button = GetDlgItem(dialog, button_id(slot, action_index));
            if index < count {
                EnableWindow(button, action_enabled(*action, index, count).into());
                ShowWindow(button, SW_SHOWNA);
                InvalidateRect(button, null(), 0);
            } else {
                ShowWindow(button, SW_HIDE);
            }
        }
    }
    if !data.scrollbar.is_null() {
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS | SIF_DISABLENOSCROLL,
            nMin: 0,
            nMax: count.saturating_sub(1) as i32,
            nPage: data.slots as u32,
            nPos: data.offset as i32,
            nTrackPos: 0,
        };
        SetScrollInfo(data.scrollbar, SB_CTL, &info, 1);
    }
    InvalidateRect(dialog, &list_field(dialog), 0);
}

unsafe fn scroll_to(dialog: HWND, offset: isize) {
    let data = manage_data(dialog);
    let max = data.entries.len().saturating_sub(data.slots) as isize;
    let offset = offset.clamp(0, max) as usize;
    if offset != data.offset {
        data.offset = offset;
        refresh(dialog);
    }
}

/// Moves keyboard focus to the given action button of the favorite at `index`,
/// scrolling it into view, or to the nearest usable button.
unsafe fn focus_action(dialog: HWND, index: usize, action_index: usize) {
    let data = manage_data(dialog);
    let count = data.entries.len();
    if count == 0 {
        return;
    }
    let index = index.min(count - 1);
    if index < data.offset {
        data.offset = index;
    } else if index >= data.offset + data.slots {
        data.offset = index + 1 - data.slots;
    }
    refresh(dialog);
    let slot = index - data.offset;
    let preferred = [action_index, 2, 0, 1];
    for candidate in preferred {
        let button = GetDlgItem(dialog, button_id(slot, candidate));
        if IsWindowEnabled(button) != 0 {
            SendMessageW(dialog, WM_NEXTDLGCTL, button as WPARAM, 1);
            return;
        }
    }
}

unsafe fn perform(dialog: HWND, index: usize, action_index: usize) {
    let data = manage_data(dialog);
    let count = data.entries.len();
    let action = ACTIONS[action_index].0;
    if index >= count || !action_enabled(action, index, count) {
        return;
    }
    let mut entries = data.entries.clone();
    let follow = match action {
        Action::Up => {
            entries.swap(index, index - 1);
            index - 1
        }
        Action::Down => {
            entries.swap(index, index + 1);
            index + 1
        }
        Action::Delete => {
            entries.remove(index);
            index
        }
    };
    if !(data.save)(&entries) {
        return;
    }
    data.entries = entries;
    if data.entries.is_empty() {
        refresh(dialog);
        InvalidateRect(dialog, null(), 1);
    } else {
        focus_action(dialog, follow, action_index);
    }
}

unsafe extern "system" fn manage_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam);
            SetWindowTextW(dialog, wide("管理收藏").as_ptr());
            let data = manage_data(dialog);
            place_dialog(
                dialog,
                GetWindow(dialog, GW_OWNER),
                MANAGE_WIDTH,
                MARGIN * 2 + LIST_INSET * 2 + data.slots as i32 * ROW_HEIGHT,
            );
            if data.entries.len() > VISIBLE_ROWS {
                let field = list_field(dialog);
                let inset = scale(LIST_INSET);
                data.scrollbar = control(dialog, "ScrollBar", "", SBS_VERT as u32, 0);
                MoveWindow(
                    data.scrollbar,
                    field.right - inset - scale(SCROLLBAR_WIDTH),
                    field.top + inset,
                    scale(SCROLLBAR_WIDTH),
                    field.bottom - field.top - inset * 2,
                    0,
                );
            }
            for slot in 0..data.slots {
                let rects = action_rects(&slot_rect(dialog, slot));
                for (action_index, (_, label)) in ACTIONS.iter().enumerate() {
                    let button = control(
                        dialog,
                        "Button",
                        label,
                        WS_TABSTOP | BS_OWNERDRAW as u32,
                        button_id(slot, action_index) as usize,
                    );
                    SendMessageW(button, WM_SETFONT, font() as WPARAM, 0);
                    let bounds = rects[action_index];
                    MoveWindow(
                        button,
                        bounds.left,
                        bounds.top,
                        bounds.right - bounds.left,
                        bounds.bottom - bounds.top,
                        0,
                    );
                }
            }
            refresh(dialog);
            if !data.entries.is_empty() {
                focus_action(dialog, 0, 1);
            }
            0
        }
        WM_CTLCOLORDLG => manage_data(dialog).chrome as isize,
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(dialog, &mut paint);
            paint_rows(dialog, dc);
            EndPaint(dialog, &paint);
            1
        }
        WM_DRAWITEM => {
            let item = &*(lparam as *const DRAWITEMSTRUCT);
            if item.CtlType == ODT_BUTTON {
                draw_button(item);
                return 1;
            }
            0
        }
        WM_VSCROLL => {
            let data = manage_data(dialog);
            let offset = data.offset as isize;
            let page = data.slots as isize;
            let target = match (wparam & 0xffff) as i32 {
                SB_LINEUP => offset - 1,
                SB_LINEDOWN => offset + 1,
                SB_PAGEUP => offset - page,
                SB_PAGEDOWN => offset + page,
                SB_TOP => 0,
                SB_BOTTOM => isize::MAX,
                SB_THUMBTRACK | SB_THUMBPOSITION => {
                    let mut info = SCROLLINFO {
                        cbSize: size_of::<SCROLLINFO>() as u32,
                        fMask: SIF_TRACKPOS,
                        ..zeroed()
                    };
                    GetScrollInfo(data.scrollbar, SB_CTL, &mut info);
                    info.nTrackPos as isize
                }
                _ => offset,
            };
            scroll_to(dialog, target);
            1
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam >> 16) as u16 as i16 as isize;
            let offset = manage_data(dialog).offset as isize;
            scroll_to(dialog, offset - delta * 3 / WHEEL_DELTA as isize);
            1
        }
        WM_COMMAND => {
            let id = wparam as u16 as i32;
            let code = (wparam >> 16) as u32;
            if id == IDCANCEL {
                EndDialog(dialog, IDCANCEL as isize);
                return 1;
            }
            let data = manage_data(dialog);
            let last = button_id(data.slots, 0);
            if code == BN_CLICKED && (ROW_BUTTON..last).contains(&id) {
                let position = (id - ROW_BUTTON) as usize;
                let (slot, action_index) = (position / ACTIONS.len(), position % ACTIONS.len());
                perform(dialog, data.offset + slot, action_index);
                return 1;
            }
            0
        }
        WM_CLOSE => {
            EndDialog(dialog, IDCANCEL as isize);
            1
        }
        _ => 0,
    }
}

unsafe fn paint_rows(dialog: HWND, dc: HDC) {
    let mut field = list_field(dialog);
    pill(dc, &field, SURFACE, BORDER);
    let data = manage_data(dialog);
    let count = data.entries.len();
    if count == 0 {
        draw_label(dc, &wide("暂无收藏"), &mut field, MUTED, DT_CENTER);
        return;
    }
    for slot in 0..data.slots {
        let index = data.offset + slot;
        let bounds = slot_rect(dialog, slot);
        fill(dc, &bounds, SURFACE);
        let Some(entry) = data.entries.get(index) else {
            continue;
        };
        if slot + 1 < data.slots && index + 1 < count {
            let line = RECT {
                left: bounds.left + scale(6),
                top: bounds.bottom - 1,
                right: bounds.right - scale(6),
                bottom: bounds.bottom,
            };
            fill(dc, &line, CHROME);
        }
        let buttons = action_rects(&bounds);
        let mut name = RECT {
            left: bounds.left + scale(10),
            right: bounds.left + scale(10 + NAME_WIDTH),
            ..bounds
        };
        draw_label(dc, &wide(&entry.name), &mut name, INK, DT_LEFT);
        let mut path = RECT {
            left: name.right + scale(12),
            right: buttons[0].left - scale(12),
            ..bounds
        };
        let directory = entry.directory.to_string_lossy();
        draw_label(dc, &wide(&directory), &mut path, MUTED, DT_LEFT);
    }
}
