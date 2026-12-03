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
    System::{
        Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
        Diagnostics::Debug::MessageBeep,
        LibraryLoader::GetModuleHandleW,
        Ole::{OleInitialize, OleUninitialize},
    },
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETSEL},
        Input::KeyboardAndMouse::SetFocus,
        Shell::*,
        WindowsAndMessaging::*,
    },
};

use crate::ui::{control, wide};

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
        style: WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32 | DS_CENTER as u32,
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
    };
    let result = DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        (&template as *const Template).cast(),
        owner,
        Some(rename_proc),
        (&mut data as *mut Rename) as LPARAM,
    );
    (result == IDOK as isize).then_some(data.text)
}

struct Rename<'a> {
    title: &'a str,
    text: String,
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
            let edit = control(
                dialog,
                "Edit",
                &data.text,
                WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                EDIT as usize,
            );
            SendMessageW(edit, EM_SETLIMITTEXT, 256, 0);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            let ok = control(
                dialog,
                "Button",
                "确定",
                WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                IDOK as usize,
            );
            let cancel = control(dialog, "Button", "取消", WS_TABSTOP, IDCANCEL as usize);
            for (hwnd, mut bounds) in [
                (
                    edit,
                    RECT {
                        left: 8,
                        top: 8,
                        right: 216,
                        bottom: 24,
                    },
                ),
                (
                    ok,
                    RECT {
                        left: 112,
                        top: 33,
                        right: 161,
                        bottom: 50,
                    },
                ),
                (
                    cancel,
                    RECT {
                        left: 167,
                        top: 33,
                        right: 216,
                        bottom: 50,
                    },
                ),
            ] {
                MapDialogRect(dialog, &mut bounds);
                MoveWindow(
                    hwnd,
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    1,
                );
            }
            SendMessageW(dialog, DM_SETDEFID, IDOK as usize, 0);
            SetFocus(edit);
            0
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
