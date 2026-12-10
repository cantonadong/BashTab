use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    io,
    mem::zeroed,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::*,
    System::{
        Diagnostics::{Debug::ReadProcessMemory, ToolHelp::*},
        Registry::*,
        Threading::*,
    },
    UI::WindowsAndMessaging::*,
};

use crate::ui::wide;

#[link(name = "ntdll.dll", kind = "raw-dylib")]
extern "system" {
    fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        data: *mut core::ffi::c_void,
        size: u32,
        returned: *mut u32,
    ) -> NTSTATUS;
}

pub struct Terminal {
    pub window: HWND,
    pub pid: u32,
    pub name: String,
    pub directory: Option<PathBuf>,
    pub launcher: PathBuf,
    style: isize,
    ex_style: isize,
    placement: WINDOWPLACEMENT,
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

impl Terminal {
    pub unsafe fn attach(window: HWND, body: HWND) -> Option<Self> {
        if !is_mintty_window(window)
            || IsWindowVisible(window) == 0
            || GetAncestor(window, GA_ROOT) != window
            || !GetWindow(window, GW_OWNER).is_null()
        {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        let process = Process(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        if process.0.is_null()
            || QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) == 0
        {
            return None;
        }
        let image = PathBuf::from(OsString::from_wide(&path[..len as usize]));
        if !image.file_name()?.eq_ignore_ascii_case("mintty.exe") {
            return None;
        }
        let bin = image.parent()?;
        let usr = bin.parent()?;
        if !bin.file_name()?.eq_ignore_ascii_case("bin")
            || !usr.file_name()?.eq_ignore_ascii_case("usr")
        {
            return None;
        }
        let launcher = usr.parent()?.join("git-bash.exe");
        if !launcher.is_file() {
            return None;
        }

        let directory = startup_directory(pid);
        let name = directory
            .as_deref()
            .map(directory_name)
            .unwrap_or_else(|| title(window));
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..zeroed()
        };
        if GetWindowPlacement(window, &mut placement) == 0 {
            return None;
        }
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        let ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let frame = WS_POPUP
            | WS_CAPTION
            | WS_THICKFRAME
            | WS_SYSMENU
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_MINIMIZE
            | WS_MAXIMIZE;
        let embedded_style = ((style as u32 & !frame) | WS_CHILD | WS_CLIPSIBLINGS) as isize;
        SetLastError(0);
        if SetWindowLongPtrW(window, GWL_STYLE, embedded_style) == 0 && GetLastError() != 0 {
            return None;
        }
        SetWindowLongPtrW(window, GWL_EXSTYLE, ex_style & !(WS_EX_APPWINDOW as isize));
        SetLastError(0);
        if SetParent(window, body).is_null() && GetLastError() != 0 {
            SetWindowLongPtrW(window, GWL_STYLE, style);
            SetWindowLongPtrW(window, GWL_EXSTYLE, ex_style);
            return None;
        }
        Some(Self {
            window,
            pid,
            name,
            directory,
            launcher,
            style,
            ex_style,
            placement,
        })
    }

    pub unsafe fn alive(&self) -> bool {
        let mut pid = 0;
        GetWindowThreadProcessId(self.window, &mut pid);
        pid == self.pid
    }

    pub unsafe fn close(&self) {
        let process = Process(OpenProcess(PROCESS_TERMINATE, 0, self.pid));
        if !process.0.is_null() && self.alive() {
            TerminateProcess(process.0, 0);
        }
    }

    pub unsafe fn release(&self) {
        if !self.alive() {
            return;
        }
        SetParent(self.window, null_mut());
        SetWindowLongPtrW(self.window, GWL_STYLE, self.style);
        SetWindowLongPtrW(self.window, GWL_EXSTYLE, self.ex_style);
        SetWindowPos(
            self.window,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let mut placement = self.placement;
        if placement.showCmd == SW_SHOW as u32 || placement.showCmd == SW_SHOWNORMAL as u32 {
            placement.showCmd = SW_SHOWNOACTIVATE as u32;
        }
        SetWindowPlacement(self.window, &placement);
    }
}

pub unsafe fn shells_with_commands() -> Option<(HashSet<u32>, HashSet<u32>)> {
    let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let snapshot = Process(handle);
    let bash = wide("bash.exe");
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..zeroed()
    };
    if Process32FirstW(snapshot.0, &mut entry) == 0 {
        return None;
    }
    let mut parents = HashSet::new();
    let mut shells = Vec::new();
    loop {
        parents.insert(entry.th32ParentProcessID);
        if entry.szExeFile.starts_with(&bash) {
            shells.push((entry.th32ParentProcessID, entry.th32ProcessID));
        }
        if Process32NextW(snapshot.0, &mut entry) == 0 {
            break;
        }
    }
    let terminals = shells.iter().map(|&(terminal, _)| terminal).collect();
    // shortcut: child processes approximate command execution, use shell integration if builtins or interactive programs must be tracked.
    let busy = shells
        .into_iter()
        .filter_map(|(terminal, shell)| parents.contains(&shell).then_some(terminal))
        .collect();
    Some((terminals, busy))
}

pub unsafe fn is_mintty_window(window: HWND) -> bool {
    let mut class = [0; 32];
    let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
    len > 0 && class[..len as usize] == [109, 105, 110, 116, 116, 121]
}

unsafe fn title(window: HWND) -> String {
    let mut title = [0; 256];
    let len = GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) as usize;
    if len == 0 {
        "Git Bash".to_owned()
    } else {
        String::from_utf16_lossy(&title[..len])
    }
}

pub fn directory_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub unsafe fn launch(launcher: &Path, directory: &Path) -> io::Result<()> {
    if !directory.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("目录无法访问\n{}", directory.display()),
        ));
    }
    // git-bash.exe never shows a window of its own (it hands off to mintty), so
    // Windows' default launch feedback would keep the "app starting" cursor up
    // until its timeout. Start it with that feedback turned off.
    let quote = u16::from(b'"');
    let mut command_line = vec![quote];
    command_line.extend(launcher.as_os_str().encode_wide());
    command_line.extend([quote, 0]);
    let directory: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut environment = Vec::new();
    for (key, value) in env::vars_os() {
        if key.eq_ignore_ascii_case("NO_COLOR") {
            continue;
        }
        environment.extend(key.encode_wide());
        environment.push(u16::from(b'='));
        environment.extend(value.encode_wide());
        environment.push(0);
    }
    environment.push(0);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        dwFlags: STARTF_FORCEOFFFEEDBACK,
        ..zeroed()
    };
    let mut process = PROCESS_INFORMATION { ..zeroed() };
    let created = CreateProcessW(
        null(),
        command_line.as_mut_ptr(),
        null(),
        null(),
        0,
        CREATE_UNICODE_ENVIRONMENT,
        environment.as_ptr().cast(),
        directory.as_ptr(),
        &startup,
        &mut process,
    );
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    Ok(())
}

pub fn find_launcher() -> Option<PathBuf> {
    if let Some(path) = [
        (HKEY_CURRENT_USER, "SOFTWARE\\GitForWindows", "InstallPath"),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\GitForWindows", "InstallPath"),
        (
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Git_is1",
            "InstallLocation",
        ),
    ]
    .into_iter()
    .filter_map(|(key, subkey, name)| read_registry_path(key, subkey, name))
    .map(|root| root.join("git-bash.exe"))
    .find(|path| path.is_file())
    {
        return Some(path);
    }
    let search = env::var_os("PATH").unwrap_or_default();
    let program_files = env::var_os("ProgramFiles").map(PathBuf::from);
    env::split_paths(&search)
        .flat_map(|path| {
            path.ancestors()
                .take(3)
                .map(Path::to_owned)
                .collect::<Vec<_>>()
        })
        .chain(program_files.into_iter().map(|path| path.join("Git")))
        .map(|path| path.join("git-bash.exe"))
        .find(|path| path.is_file())
}

fn read_registry_path(key: HKEY, subkey: &str, name: &str) -> Option<PathBuf> {
    unsafe {
        let mut data = [0u16; 2048];
        let mut bytes = size_of_val(&data) as u32;
        let status = RegGetValueW(
            key,
            wide(subkey).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        );
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = data.iter().position(|&c| c == 0)?;
        Some(PathBuf::from(OsString::from_wide(&data[..len])))
    }
}

unsafe fn startup_directory(pid: u32) -> Option<PathBuf> {
    let process = Process(OpenProcess(
        PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
        0,
        pid,
    ));
    if process.0.is_null() {
        return None;
    }

    // shortcut: read the Windows x64/WOW64 process parameters, revisit the offsets if Windows changes the layout.
    let mut wow_peb = 0usize;
    if NtQueryInformationProcess(
        process.0,
        26,
        (&mut wow_peb as *mut usize).cast(),
        size_of::<usize>() as u32,
        null_mut(),
    ) < 0
    {
        return None;
    }
    let (directory, pointer_offset, pointer_size) = if wow_peb != 0 {
        let mut pointer = [0; 4];
        read_process(process.0, wow_peb.checked_add(0x10)?, &mut pointer)?;
        (u32::from_le_bytes(pointer) as usize, 4, 4)
    } else {
        let mut info = [0usize; 6];
        if NtQueryInformationProcess(
            process.0,
            0,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as u32,
            null_mut(),
        ) < 0
        {
            return None;
        }
        let mut pointer = [0; 8];
        read_process(process.0, info[1].checked_add(0x20)?, &mut pointer)?;
        (usize::from_le_bytes(pointer), 8, 8)
    };
    if directory == 0 {
        return None;
    }
    let field = directory.checked_add(if pointer_size == 4 { 0x24 } else { 0x38 })?;
    let mut descriptor = [0; 16];
    read_process(
        process.0,
        field,
        &mut descriptor[..pointer_offset + pointer_size],
    )?;
    let length = u16::from_le_bytes(descriptor[..2].try_into().ok()?) as usize;
    let capacity = u16::from_le_bytes(descriptor[2..4].try_into().ok()?) as usize;
    if length == 0 || length % 2 != 0 || length > capacity {
        return None;
    }
    let pointer = usize::from_le_bytes(
        descriptor[pointer_offset..pointer_offset + 8]
            .try_into()
            .ok()?,
    );
    let mut data = vec![0; length];
    read_process(process.0, pointer, &mut data)?;
    let path = data
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    if path.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(&path));
    path.is_absolute().then_some(path)
}

unsafe fn read_process(process: HANDLE, address: usize, buffer: &mut [u8]) -> Option<()> {
    let mut bytes = 0;
    let result = ReadProcessMemory(
        process,
        address as _,
        buffer.as_mut_ptr().cast(),
        buffer.len(),
        &mut bytes,
    );
    (result != 0 && bytes == buffer.len()).then_some(())
}
