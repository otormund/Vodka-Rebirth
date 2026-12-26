//! Resolve XInput dynamically, with no app-directory import before the core's
//! public launch authorization. A single process-lifetime typed table keeps
//! the original polling and rumble ABI, without name lookup on the hot path.
use super::xinput_selection::{Dispatch, Lane};
use std::{
    ffi::{CStr, OsStr, OsString},
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_DEVICE_NOT_CONNECTED, FARPROC, HMODULE},
    System::{
        LibraryLoader::{
            GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryExW,
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        },
        SystemInformation::GetSystemDirectoryW,
    },
    UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION},
};

type GetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
type SetState = unsafe extern "system" fn(u32, *const XINPUT_VIBRATION) -> u32;

struct Api {
    get: GetState,
    set: SetState,
}

impl Api {
    fn bind(mut resolve: impl FnMut(&CStr) -> FARPROC) -> io::Result<Self> {
        let get = resolve(c"XInputGetState")
            .ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"XInputGetState export missing"))?;
        let set = resolve(c"XInputSetState")
            .ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"XInputSetState export missing"))?;
        // SAFETY: these two exact Win32 XInput exports have the documented
        // signatures above. The loader's module references live until exit.
        Ok(Self { get: unsafe{std::mem::transmute::<unsafe extern "system" fn()->isize,GetState>(get)},
            set: unsafe{std::mem::transmute::<unsafe extern "system" fn()->isize,SetState>(set)} })
    }

    fn get_state(&self, slot:u32, state:&mut XINPUT_STATE)->u32{
        // SAFETY: live writable state with the Win32 XINPUT_STATE layout.
        unsafe{(self.get)(slot,state)}
    }

    fn set_state(&self, slot:u32, vibration:&XINPUT_VIBRATION)->u32{
        // SAFETY: live readable Win32 XINPUT_VIBRATION.
        unsafe{(self.set)(slot,vibration)}
    }
}

static API: Dispatch<Api> = Dispatch::new();
const XINPUT_DLL:&str="xinput1_4.dll";

fn path_text(path:&Path)->String{
    let text=path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).replace('/',"\\").to_ascii_lowercase()
}

fn module_path(module:HMODULE)->io::Result<PathBuf>{
    let mut wide=[0u16;32768];
    // SAFETY: live loader module, writable buffer measured in wide chars.
    let len=unsafe{GetModuleFileNameW(module,wide.as_mut_ptr(),wide.len() as u32)} as usize;
    if len==0 || len>=wide.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&wide[..len])))
}

fn system_path()->io::Result<PathBuf>{
    let mut wide=[0u16;32768];
    // SAFETY: writable documented wide-character buffer.
    let len=unsafe{GetSystemDirectoryW(wide.as_mut_ptr(),wide.len() as u32)} as usize;
    if len==0 || len>=wide.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&wide[..len])).join(XINPUT_DLL))
}

fn load_api(path:&Path,lane:Lane)->io::Result<Api>{
    let mut components=path.components();
    if !matches!(components.next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)))
        || !matches!(components.next(),Some(Component::RootDir))
        || !components.all(|c|matches!(c,Component::Normal(_)))
        || !path.file_name().is_some_and(|name|name.eq_ignore_ascii_case(OsStr::new(XINPUT_DLL))){
        return Err(io::Error::new(io::ErrorKind::InvalidInput,"Expected an absolute local XInput DLL path"));
    }
    // A conflicting same-basename module makes VISE's own named lookups
    // ambiguous. Refuse rather than attempting a second proxy bootstrap.
    let name:Vec<u16>=OsStr::new(XINPUT_DLL).encode_wide().chain([0]).collect();
    // SAFETY: terminated DLL basename, object is held by its original owner.
    let resident=unsafe{GetModuleHandleW(name.as_ptr())};
    if !resident.is_null(){
        if lane==Lane::Vise || path_text(&module_path(resident).map_err(|e|io::Error::new(io::ErrorKind::PermissionDenied,e))?)!=path_text(path){
            return Err(io::Error::new(io::ErrorKind::AlreadyExists,"A conflicting XInput module is already loaded"));
        }
    }

    let wide:Vec<u16>=path.as_os_str().encode_wide().chain([0]).collect();
    let flags=match lane {
        Lane::System=>LOAD_LIBRARY_SEARCH_SYSTEM32,
        Lane::Vise=>LOAD_LIBRARY_SEARCH_APPLICATION_DIR|LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    // SAFETY: terminated absolute path, fixed search flags. VISE is passed
    // only from the core's independently authorized, pinned Play selection.
    // Its original proxy DllMain starts its bootstrap thread; no separate
    // bootstrap export is invoked here. Keep the module resident until exit.
    let module=unsafe{LoadLibraryExW(wide.as_ptr(),null_mut(),flags)};
    if module.is_null(){
        let error=io::Error::last_os_error();
        // A missing OS XInput runtime is an unavailable controller, not
        // authorization to search elsewhere. The VISE path must load.
        return Err(if lane==Lane::System {io::Error::new(io::ErrorKind::NotFound,error)} else {error});
    }
    let actual=module_path(module).map_err(|e|io::Error::new(io::ErrorKind::PermissionDenied,e))?;
    if path_text(&actual)!=path_text(path){
        return Err(io::Error::new(io::ErrorKind::PermissionDenied,"Loaded XInput path differs from the selected DLL"));
    }
    Api::bind(|name|{
        // SAFETY: live loader module and exact NUL-terminated export name.
        unsafe{GetProcAddress(module,name.as_ptr().cast())}
    })
}

fn load_system()->io::Result<Api>{
    let path=system_path().map_err(|e|io::Error::new(io::ErrorKind::NotFound,e))?;
    load_api(&path,Lane::System)
}

/// Resolve the OS XInput DLL before SDL/vendor initialization; it is also
/// the lazy default for the internal runner. Never search the application
/// directory or select a third-party DLL based on environment variables.
pub fn select_system_xinput()->io::Result<()>{
    match API.select(Lane::System,load_system) {
        Ok(_)=>Ok(()),
        Err(error) if error.kind()==io::ErrorKind::NotFound=>{
            tracing::warn!(%error,"system XInput unavailable; controllers disconnected");
            Ok(())
        }
        Err(error)=>Err(error),
    }
}

/// Called once by the public core only after its exact local VISE selection
/// is independently authorized and pinned, and before any GameInput query.
pub fn select_vise_xinput(proxy:&Path)->io::Result<()>{
    API.select(Lane::Vise,||load_api(proxy,Lane::Vise)).map(|_|())
}

pub(super) fn get_state(slot:u32,state:&mut XINPUT_STATE)->u32{
    API.current(load_system).map_or(ERROR_DEVICE_NOT_CONNECTED,|api|api.get_state(slot,state))
}

pub(super) fn set_state(slot:u32,vibration:&XINPUT_VIBRATION)->u32{
    API.current(load_system).map_or(ERROR_DEVICE_NOT_CONNECTED,|api|api.set_state(slot,vibration))
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn typed_exports_preserve_slots_struct_layout_and_result_codes(){
        unsafe extern "system" fn get(slot:u32,state:*mut XINPUT_STATE)->u32{
            // SAFETY: the test passes a live writable state through Api.
            unsafe{(*state).dwPacketNumber=slot+77};
            0
        }
        unsafe extern "system" fn set(slot:u32,vibration:*const XINPUT_VIBRATION)->u32{
            // SAFETY: the test passes a live readable vibration through Api.
            assert_eq!(unsafe{(*vibration).wLeftMotorSpeed},123);
            assert_eq!(unsafe{(*vibration).wRightMotorSpeed},456);
            1167+slot
        }
        let mut names=Vec::new();
        let api=Api::bind(|name|{
            names.push(name.to_bytes().to_vec());
            match name{
                // SAFETY: the fixture matches the exact typed API and is
                // called only after binding casts it to that same signature.
                n if n==c"XInputGetState"=>Some(unsafe{std::mem::transmute::<GetState,unsafe extern "system" fn()->isize>(get)}),
                n if n==c"XInputSetState"=>Some(unsafe{std::mem::transmute::<SetState,unsafe extern "system" fn()->isize>(set)}),
                _=>None,
            }
        }).unwrap();
        assert_eq!(names,vec![b"XInputGetState".to_vec(),b"XInputSetState".to_vec()]);
        let mut state=XINPUT_STATE::default();
        assert_eq!(api.get_state(2,&mut state),0);
        assert_eq!(state.dwPacketNumber,79);
        assert_eq!(api.set_state(3,&XINPUT_VIBRATION{wLeftMotorSpeed:123,wRightMotorSpeed:456}),1170);
        assert!(Api::bind(|_|None).is_err());
    }
}
