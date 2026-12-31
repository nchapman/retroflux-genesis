//! Exercise the registered tables on the same owner thread as cartridge parity.
#[path = "../../../tests/support/cd.rs"]
mod cd;

use super::{CStr, CString, Cell, RefCell, c_void, sys};
use retroflux_sdk::Load;
use std::ffi::c_char;

thread_local! {
    static SYSTEM: RefCell<CString> = RefCell::default();
    static EXT: Cell<Option<sys::retro_disk_control_ext_callback>> = const { Cell::new(None) };
    static LEGACY: Cell<Option<sys::retro_disk_control_callback>> = const { Cell::new(None) };
    static COMMAND: Cell<&'static CStr> = const { Cell::new(c"status") };
    static MESSAGE: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "C" fn environment<const EXTENDED: bool, const BASIC: bool>(
    command: u32,
    data: *mut c_void,
) -> bool {
    // SAFETY: each command identifies its live payload. Copy tables before
    // returning; the system directory and option strings outlive each load.
    unsafe {
        match command {
            sys::RETRO_ENVIRONMENT_GET_SYSTEM_DIRECTORY => {
                SYSTEM.with_borrow(|path| data.cast::<*const c_char>().write(path.as_ptr()));
            }
            sys::RETRO_ENVIRONMENT_GET_DISK_CONTROL_INTERFACE_VERSION => {
                data.cast::<u32>().write(1)
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_EXT_INTERFACE => {
                EXT.set(Some(*data.cast()));
                return EXTENDED;
            }
            sys::RETRO_ENVIRONMENT_SET_DISK_CONTROL_INTERFACE => {
                LEGACY.set(Some(*data.cast()));
                return BASIC;
            }
            sys::RETRO_ENVIRONMENT_GET_VARIABLE_UPDATE => data.cast::<bool>().write(true),
            sys::RETRO_ENVIRONMENT_GET_VARIABLE => {
                let query = &mut *data.cast::<sys::retro_variable>();
                if CStr::from_ptr(query.key) != c"retroflux_genesis_disc" {
                    return false;
                }
                query.value = COMMAND.get().as_ptr();
            }
            sys::RETRO_ENVIRONMENT_SET_MESSAGE => {
                MESSAGE.set(true);
                return false;
            }
            _ => return super::environment(command, data),
        }
    }
    true
}

pub fn exercise() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let list = cd::set(root);
    let bios = cd::bios(b'U');
    std::fs::write(root.join("bios_CD_U.bin"), &bios).unwrap();
    SYSTEM.set(CString::new(root.to_str().unwrap()).unwrap());
    let path = CString::new(list.to_str().unwrap()).unwrap();
    let load = || super::load_path(Some(&path));
    let native =
        || crate::Native::load(Load::path(&list).firmware(&[("bios_CD_U.bin", &bios)])).unwrap();

    // Neither interface nor player notices are required to operate the menu.
    super::init_with(environment::<false, false>);
    assert!(EXT.take().is_some() && LEGACY.take().is_some());
    load();
    let mut host = native();
    COMMAND.set(c"open");
    host.session_mut()
        .set_option("retroflux_genesis_disc", "open")
        .unwrap();
    crate::step(&mut host);
    assert!(MESSAGE.take());
    crate::step(&mut host);
    assert!(!MESSAGE.take());
    super::unload();
    super::deinit();

    super::init_with(environment::<false, true>);
    assert!(EXT.take().is_some());
    let legacy = LEGACY.take().unwrap();
    // SAFETY: serial owner-thread calls to copied callbacks within this init.
    unsafe {
        let count = legacy.get_num_images.unwrap();
        let index = legacy.get_image_index.unwrap();
        let open = legacy.set_eject_state.unwrap();
        load();
        assert!(open(true) && legacy.set_image_index.unwrap()(1) && open(false));
        assert_eq!((count(), index()), (3, 1));
        super::unload();
        assert_eq!(count(), 0);
        load();
        assert_eq!(
            (count(), index(), legacy.get_eject_state.unwrap()()),
            (3, 0, false)
        );
        super::unload();
    }
    super::deinit();

    super::init_with(environment::<true, false>);
    assert!(LEGACY.take().is_none());
    let table = EXT.take().unwrap();
    // SAFETY: copied callbacks invoked serially, with live path storage.
    unsafe {
        let initial = table.set_initial_image.unwrap();
        let count = table.get_num_images.unwrap();
        let index = table.get_image_index.unwrap();
        let ejected = table.get_eject_state.unwrap();
        let second = CString::new(root.join("two.cue").to_str().unwrap()).unwrap();
        assert!(initial(1, second.as_ptr()));
        load();
        assert_eq!((count(), index(), ejected()), (3, 1, false));
        super::unload();
        assert_eq!(count(), 0);
        std::fs::remove_file(root.join("two.bin")).unwrap();
        assert!(initial(1, second.as_ptr()));
        load();
        assert_eq!((count(), index(), ejected()), (3, 0, false));
        crate::step(&mut native());
        assert!(table.set_eject_state.unwrap()(true));
        assert!(!table.set_image_index.unwrap()(1));
        assert_eq!((count(), index(), ejected()), (3, 0, true));
        super::unload();
    }
    super::deinit();
}
