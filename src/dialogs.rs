use std::{
    ffi::OsString,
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
        Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT, EM_SETSEL, ODT_BUTTON},
        HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
        Input::KeyboardAndMouse::{GetFocus, SetFocus},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

use crate::ui::{
    control, draw_button, font, pill, scale, wide, BORDER, CHROME, FOCUS, INK, SURFACE,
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

pub unsafe fn rename(owner: HWND, original: &str, title: &str) -> Option<String> {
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
    let mut data = Rename {
        title,
        text: original.to_owned(),
        chrome: CreateSolidBrush(CHROME),
        surface: CreateSolidBrush(SURFACE),
    };
    let result = DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        (&template as *const Template).cast(),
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

unsafe fn place_dialog(dialog: HWND, owner: HWND) {
    let mut frame = RECT {
        left: 0,
        top: 0,
        right: scale(DIALOG_WIDTH),
        bottom: scale(DIALOG_HEIGHT),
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
            place_dialog(dialog, GetWindow(dialog, GW_OWNER));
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
