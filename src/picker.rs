use crate::engine::Result;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    core::w,
    Win32::{
        Foundation::HWND,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST,
            FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        },
    },
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn choose(frame: &eframe::Frame, folder: bool) -> Result<Option<PathBuf>> {
    let RawWindowHandle::Win32(handle) = frame.window_handle()?.as_raw() else {
        return Err("Не удалось открыть диалог Windows.".into());
    };
    // The dialog is modal on the GUI thread. The owner and shell path are valid for the calls below.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
        if folder {
            dialog.SetOptions(options | FOS_PICKFOLDERS)?;
            dialog.SetTitle(w!("Выберите папку с portable-программой"))?;
        } else {
            dialog.SetOptions(options | FOS_FILEMUSTEXIST)?;
            dialog.SetTitle(w!("Выберите скачанный EXE или ZIP"))?;
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Portable-программы (*.exe; *.zip)"),
                pszSpec: w!("*.exe;*.zip"),
            }])?;
        }
        match dialog.Show(HWND(handle.hwnd.get() as _)) {
            Err(error) if error.code().0 as u32 == 0x800704C7 => return Ok(None),
            result => result?,
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(result))
    }
}
