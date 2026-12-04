//! Wayland ScreenCast portal (`org.freedesktop.portal.ScreenCast`) + PipeWire
//! capture via `libdbus-1.so.3` (loaded dynamically, zero `-dev` headers) and
//! `gst-launch-1.0` (`pipewiresrc`).
//!
//! Flow:
//! 1. Connect to the session D-Bus (`dbus_bus_get`).
//! 2. `CreateSession` -> wait for `Request.Response` -> `session_handle`.
//! 3. `SelectSources` (Monitor | Window, cursor embedded) -> wait for `Response`.
//! 4. `Start` (shows native compositor picker) -> wait for `Response` -> `node_id` + dimensions.
//! 5. `OpenPipeWireRemote` -> receives the PipeWire UNIX file descriptor (`DBUS_TYPE_UNIX_FD`).
//! 6. Clear `FD_CLOEXEC` on that FD and spawn `gst-launch-1.0 -q pipewiresrc fd=<fd> path=<node_id>`
//!    outputting packed RGB24 frames on stdout; a reader thread keeps the latest frame ready so
//!    [`WaylandCapturer::capture_rgb`] never stalls when the desktop is static.

#![cfg(target_os = "linux")]

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::capture::fit_dimensions;

/// Returns `true` when running inside a Wayland session.
pub fn is_wayland_session() -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    std::env::var("XDG_SESSION_TYPE")
        .map(|v| v.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
}

const RTLD_NOW: c_int = 2;
const F_GETFD: c_int = 1;
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;

const DBUS_BUS_SESSION: c_int = 0;
const DBUS_MESSAGE_TYPE_SIGNAL: c_int = 4;

const DBUS_TYPE_UINT32: c_int = b'u' as c_int;
const DBUS_TYPE_INT32: c_int = b'i' as c_int;
const DBUS_TYPE_BOOLEAN: c_int = b'b' as c_int;
const DBUS_TYPE_STRING: c_int = b's' as c_int;
const DBUS_TYPE_OBJECT_PATH: c_int = b'o' as c_int;
const DBUS_TYPE_UNIX_FD: c_int = b'h' as c_int;
const DBUS_TYPE_ARRAY: c_int = b'a' as c_int;
const DBUS_TYPE_VARIANT: c_int = b'v' as c_int;
const DBUS_TYPE_STRUCT: c_int = b'r' as c_int;
const DBUS_TYPE_DICT_ENTRY: c_int = b'e' as c_int;

#[repr(C)]
struct DBusError {
    name: *const c_char,
    message: *const c_char,
    dummy: c_uint,
    padding1: *const c_void,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct DBusMessageIter {
    dummy1: *mut c_void,
    dummy2: *mut c_void,
    dummy3: u32,
    dummy4: c_int,
    dummy5: c_int,
    dummy6: c_int,
    dummy7: c_int,
    dummy8: c_int,
    dummy9: c_int,
    dummy10: c_int,
    dummy11: c_int,
    pad1: c_int,
    pad2: c_int,
    pad2_added_by_rust: c_int,
    pad3: *mut c_void,
}

impl Default for DBusMessageIter {
    fn default() -> Self {
        // SAFETY: zero-initialized iterator is immediately populated by `dbus_message_iter_init*`.
        unsafe { std::mem::zeroed() }
    }
}

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
}

type FnErrorInit = unsafe extern "C" fn(*mut DBusError);
type FnErrorFree = unsafe extern "C" fn(*mut DBusError);
type FnErrorIsSet = unsafe extern "C" fn(*const DBusError) -> c_int;
type FnBusGet = unsafe extern "C" fn(c_int, *mut DBusError) -> *mut c_void;
type FnBusGetUniqueName = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type FnBusAddMatch = unsafe extern "C" fn(*mut c_void, *const c_char, *mut DBusError);
type FnConnSendReply =
    unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, *mut DBusError) -> *mut c_void;
type FnConnReadWrite = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type FnConnPopMessage = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type FnConnUnref = unsafe extern "C" fn(*mut c_void);
type FnMsgNewMethodCall =
    unsafe extern "C" fn(*const c_char, *const c_char, *const c_char, *const c_char) -> *mut c_void;
type FnMsgUnref = unsafe extern "C" fn(*mut c_void);
type FnMsgGetType = unsafe extern "C" fn(*mut c_void) -> c_int;
type FnMsgGetPath = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type FnMsgIsSignal = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type FnIterInitAppend = unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter);
type FnIterAppendBasic = unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_void) -> c_int;
type FnIterOpenContainer =
    unsafe extern "C" fn(*mut DBusMessageIter, c_int, *const c_char, *mut DBusMessageIter) -> c_int;
type FnIterCloseContainer =
    unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter) -> c_int;
type FnIterInit = unsafe extern "C" fn(*mut c_void, *mut DBusMessageIter) -> c_int;
type FnIterGetArgType = unsafe extern "C" fn(*mut DBusMessageIter) -> c_int;
type FnIterNext = unsafe extern "C" fn(*mut DBusMessageIter) -> c_int;
type FnIterRecurse = unsafe extern "C" fn(*mut DBusMessageIter, *mut DBusMessageIter);
type FnIterGetBasic = unsafe extern "C" fn(*mut DBusMessageIter, *mut c_void);

struct DbusLib {
    handle: *mut c_void,
    error_init: FnErrorInit,
    error_free: FnErrorFree,
    error_is_set: FnErrorIsSet,
    bus_get: FnBusGet,
    bus_get_unique_name: FnBusGetUniqueName,
    bus_add_match: FnBusAddMatch,
    conn_send_reply: FnConnSendReply,
    conn_read_write: FnConnReadWrite,
    conn_pop_message: FnConnPopMessage,
    conn_unref: FnConnUnref,
    msg_new_method_call: FnMsgNewMethodCall,
    msg_unref: FnMsgUnref,
    msg_get_type: FnMsgGetType,
    msg_get_path: FnMsgGetPath,
    msg_is_signal: FnMsgIsSignal,
    iter_init_append: FnIterInitAppend,
    iter_append_basic: FnIterAppendBasic,
    iter_open_container: FnIterOpenContainer,
    iter_close_container: FnIterCloseContainer,
    iter_init: FnIterInit,
    iter_get_arg_type: FnIterGetArgType,
    iter_next: FnIterNext,
    iter_recurse: FnIterRecurse,
    iter_get_basic: FnIterGetBasic,
}

unsafe fn dsym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Result<T, String> {
    let ptr = dlsym(lib, name.as_ptr().cast());
    if ptr.is_null() {
        let label = std::str::from_utf8(&name[..name.len().saturating_sub(1)]).unwrap_or("?");
        return Err(format!("símbolo D-Bus ausente: {label}"));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

impl DbusLib {
    unsafe fn load() -> Result<Self, String> {
        let handle = dlopen(c"libdbus-1.so.3".as_ptr(), RTLD_NOW);
        if handle.is_null() {
            return Err("libdbus-1.so.3 não encontrada".to_owned());
        }
        let res = (|| -> Result<Self, String> {
            Ok(Self {
                handle,
                error_init: dsym(handle, b"dbus_error_init\0")?,
                error_free: dsym(handle, b"dbus_error_free\0")?,
                error_is_set: dsym(handle, b"dbus_error_is_set\0")?,
                bus_get: dsym(handle, b"dbus_bus_get\0")?,
                bus_get_unique_name: dsym(handle, b"dbus_bus_get_unique_name\0")?,
                bus_add_match: dsym(handle, b"dbus_bus_add_match\0")?,
                conn_send_reply: dsym(handle, b"dbus_connection_send_with_reply_and_block\0")?,
                conn_read_write: dsym(handle, b"dbus_connection_read_write\0")?,
                conn_pop_message: dsym(handle, b"dbus_connection_pop_message\0")?,
                conn_unref: dsym(handle, b"dbus_connection_unref\0")?,
                msg_new_method_call: dsym(handle, b"dbus_message_new_method_call\0")?,
                msg_unref: dsym(handle, b"dbus_message_unref\0")?,
                msg_get_type: dsym(handle, b"dbus_message_get_type\0")?,
                msg_get_path: dsym(handle, b"dbus_message_get_path\0")?,
                msg_is_signal: dsym(handle, b"dbus_message_is_signal\0")?,
                iter_init_append: dsym(handle, b"dbus_message_iter_init_append\0")?,
                iter_append_basic: dsym(handle, b"dbus_message_iter_append_basic\0")?,
                iter_open_container: dsym(handle, b"dbus_message_iter_open_container\0")?,
                iter_close_container: dsym(handle, b"dbus_message_iter_close_container\0")?,
                iter_init: dsym(handle, b"dbus_message_iter_init\0")?,
                iter_get_arg_type: dsym(handle, b"dbus_message_iter_get_arg_type\0")?,
                iter_next: dsym(handle, b"dbus_message_iter_next\0")?,
                iter_recurse: dsym(handle, b"dbus_message_iter_recurse\0")?,
                iter_get_basic: dsym(handle, b"dbus_message_iter_get_basic\0")?,
            })
        })();
        if res.is_err() {
            dlclose(handle);
        }
        res
    }

    unsafe fn append_dict_str(&self, dict: &mut DBusMessageIter, key: &str, val: &str) {
        let mut entry = DBusMessageIter::default();
        let mut variant = DBusMessageIter::default();
        let c_key = CString::new(key).unwrap();
        let c_val = CString::new(val).unwrap();
        let key_ptr = c_key.as_ptr();
        let val_ptr = c_val.as_ptr();
        (self.iter_open_container)(dict, DBUS_TYPE_DICT_ENTRY, null(), &mut entry);
        (self.iter_append_basic)(
            &mut entry,
            DBUS_TYPE_STRING,
            (&key_ptr as *const *const c_char).cast(),
        );
        (self.iter_open_container)(&mut entry, DBUS_TYPE_VARIANT, c"s".as_ptr(), &mut variant);
        (self.iter_append_basic)(
            &mut variant,
            DBUS_TYPE_STRING,
            (&val_ptr as *const *const c_char).cast(),
        );
        (self.iter_close_container)(&mut entry, &mut variant);
        (self.iter_close_container)(dict, &mut entry);
    }

    unsafe fn append_dict_u32(&self, dict: &mut DBusMessageIter, key: &str, val: u32) {
        let mut entry = DBusMessageIter::default();
        let mut variant = DBusMessageIter::default();
        let c_key = CString::new(key).unwrap();
        let key_ptr = c_key.as_ptr();
        (self.iter_open_container)(dict, DBUS_TYPE_DICT_ENTRY, null(), &mut entry);
        (self.iter_append_basic)(
            &mut entry,
            DBUS_TYPE_STRING,
            (&key_ptr as *const *const c_char).cast(),
        );
        (self.iter_open_container)(&mut entry, DBUS_TYPE_VARIANT, c"u".as_ptr(), &mut variant);
        (self.iter_append_basic)(&mut variant, DBUS_TYPE_UINT32, (&val as *const u32).cast());
        (self.iter_close_container)(&mut entry, &mut variant);
        (self.iter_close_container)(dict, &mut entry);
    }

    unsafe fn append_dict_bool(&self, dict: &mut DBusMessageIter, key: &str, val: bool) {
        let mut entry = DBusMessageIter::default();
        let mut variant = DBusMessageIter::default();
        let c_key = CString::new(key).unwrap();
        let key_ptr = c_key.as_ptr();
        let b: u32 = u32::from(val);
        (self.iter_open_container)(dict, DBUS_TYPE_DICT_ENTRY, null(), &mut entry);
        (self.iter_append_basic)(
            &mut entry,
            DBUS_TYPE_STRING,
            (&key_ptr as *const *const c_char).cast(),
        );
        (self.iter_open_container)(&mut entry, DBUS_TYPE_VARIANT, c"b".as_ptr(), &mut variant);
        (self.iter_append_basic)(&mut variant, DBUS_TYPE_BOOLEAN, (&b as *const u32).cast());
        (self.iter_close_container)(&mut entry, &mut variant);
        (self.iter_close_container)(dict, &mut entry);
    }

    unsafe fn read_cstr(&self, it: &mut DBusMessageIter) -> Option<String> {
        let mut ptr: *const c_char = null();
        (self.iter_get_basic)(it, (&mut ptr as *mut *const c_char).cast());
        if ptr.is_null() {
            None
        } else {
            Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    }

    unsafe fn read_u32(&self, it: &mut DBusMessageIter) -> u32 {
        let mut v: u32 = 0;
        (self.iter_get_basic)(it, (&mut v as *mut u32).cast());
        v
    }

    unsafe fn read_i32(&self, it: &mut DBusMessageIter) -> i32 {
        let mut v: i32 = 0;
        (self.iter_get_basic)(it, (&mut v as *mut i32).cast());
        v
    }

    unsafe fn check_err(&self, err: &mut DBusError, ctx: &str) -> Result<(), String> {
        if (self.error_is_set)(err) != 0 {
            let msg = if err.message.is_null() {
                "erro D-Bus desconhecido".to_owned()
            } else {
                CStr::from_ptr(err.message).to_string_lossy().into_owned()
            };
            (self.error_free)(err);
            return Err(format!("{ctx}: {msg}"));
        }
        Ok(())
    }

    unsafe fn wait_portal_response(
        &self,
        conn: *mut c_void,
        expected_path: &str,
        timeout: Duration,
    ) -> Result<(u32, *mut c_void), String> {
        let deadline = Instant::now() + timeout;
        loop {
            loop {
                let msg = (self.conn_pop_message)(conn);
                if msg.is_null() {
                    break;
                }
                if (self.msg_get_type)(msg) == DBUS_MESSAGE_TYPE_SIGNAL
                    && (self.msg_is_signal)(
                        msg,
                        c"org.freedesktop.portal.Request".as_ptr(),
                        c"Response".as_ptr(),
                    ) != 0
                {
                    let p = (self.msg_get_path)(msg);
                    let path_ok =
                        !p.is_null() && CStr::from_ptr(p).to_str().ok() == Some(expected_path);
                    if path_ok {
                        let mut it = DBusMessageIter::default();
                        if (self.iter_init)(msg, &mut it) != 0
                            && (self.iter_get_arg_type)(&mut it) == DBUS_TYPE_UINT32
                        {
                            let code = self.read_u32(&mut it);
                            return Ok((code, msg));
                        }
                    }
                }
                (self.msg_unref)(msg);
            }
            if Instant::now() >= deadline {
                return Err("tempo esgotado aguardando o portal Wayland".to_owned());
            }
            (self.conn_read_write)(conn, 100);
        }
    }
}

impl Drop for DbusLib {
    fn drop(&mut self) {
        unsafe {
            dlclose(self.handle);
        }
    }
}

struct PortalSessionInfo {
    session_handle: String,
    node_id: u32,
    pw_fd: c_int,
    width: u32,
    height: u32,
}

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_token(prefix: &str) -> String {
    let n = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("cpx_{prefix}_{}_{n}", std::process::id())
}

fn sender_segment(unique_name: &str) -> String {
    unique_name.trim_start_matches(':').replace('.', "_")
}

unsafe fn negotiate_portal_screencast() -> Result<(DbusLib, *mut c_void, PortalSessionInfo), String>
{
    let lib = DbusLib::load()?;
    let mut err = DBusError {
        name: null(),
        message: null(),
        dummy: 0,
        padding1: null(),
    };
    (lib.error_init)(&mut err);

    let conn = (lib.bus_get)(DBUS_BUS_SESSION, &mut err);
    lib.check_err(&mut err, "D-Bus sessão")?;
    if conn.is_null() {
        return Err("não foi possível conectar ao barramento D-Bus da sessão".to_owned());
    }

    let unique_ptr = (lib.bus_get_unique_name)(conn);
    if unique_ptr.is_null() {
        (lib.conn_unref)(conn);
        return Err("nome D-Bus da sessão indisponível".to_owned());
    }
    let sender = sender_segment(&CStr::from_ptr(unique_ptr).to_string_lossy());

    let match_rule = c"type='signal',interface='org.freedesktop.portal.Request',member='Response'";
    (lib.bus_add_match)(conn, match_rule.as_ptr(), &mut err);
    let _ = lib.check_err(&mut err, "dbus_bus_add_match");

    // 1. CreateSession
    let tok1 = next_token("create");
    let sess_tok = next_token("sess");
    let req_path_1 = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok1}");

    let call = (lib.msg_new_method_call)(
        c"org.freedesktop.portal.Desktop".as_ptr(),
        c"/org/freedesktop/portal/desktop".as_ptr(),
        c"org.freedesktop.portal.ScreenCast".as_ptr(),
        c"CreateSession".as_ptr(),
    );
    let mut args = DBusMessageIter::default();
    let mut dict = DBusMessageIter::default();
    (lib.iter_init_append)(call, &mut args);
    (lib.iter_open_container)(&mut args, DBUS_TYPE_ARRAY, c"{sv}".as_ptr(), &mut dict);
    lib.append_dict_str(&mut dict, "handle_token", &tok1);
    lib.append_dict_str(&mut dict, "session_handle_token", &sess_tok);
    (lib.iter_close_container)(&mut args, &mut dict);

    let reply = (lib.conn_send_reply)(conn, call, 5000, &mut err);
    (lib.msg_unref)(call);
    if let Err(e) = lib.check_err(&mut err, "ScreenCast.CreateSession") {
        (lib.conn_unref)(conn);
        return Err(e);
    }
    let req_path_1 = extract_object_path_reply(&lib, reply).unwrap_or(req_path_1);
    if !reply.is_null() {
        (lib.msg_unref)(reply);
    }

    let (code, resp_msg) =
        match lib.wait_portal_response(conn, &req_path_1, Duration::from_secs(10)) {
            Ok(r) => r,
            Err(e) => {
                (lib.conn_unref)(conn);
                return Err(e);
            }
        };
    let session_handle = parse_create_session_handle(&lib, resp_msg);
    (lib.msg_unref)(resp_msg);
    if code != 0 {
        (lib.conn_unref)(conn);
        return Err("portal ScreenCast rejeitou CreateSession".to_owned());
    }
    let Some(session_handle) = session_handle else {
        (lib.conn_unref)(conn);
        return Err("portal ScreenCast não retornou session_handle".to_owned());
    };

    // 2. SelectSources (Monitor | Window, cursor embedded)
    let tok2 = next_token("select");
    let req_path_2 = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok2}");
    let c_sess = CString::new(session_handle.as_str()).unwrap();
    let sess_ptr = c_sess.as_ptr();

    let call = (lib.msg_new_method_call)(
        c"org.freedesktop.portal.Desktop".as_ptr(),
        c"/org/freedesktop/portal/desktop".as_ptr(),
        c"org.freedesktop.portal.ScreenCast".as_ptr(),
        c"SelectSources".as_ptr(),
    );
    let mut args = DBusMessageIter::default();
    let mut dict = DBusMessageIter::default();
    (lib.iter_init_append)(call, &mut args);
    (lib.iter_append_basic)(
        &mut args,
        DBUS_TYPE_OBJECT_PATH,
        (&sess_ptr as *const *const c_char).cast(),
    );
    (lib.iter_open_container)(&mut args, DBUS_TYPE_ARRAY, c"{sv}".as_ptr(), &mut dict);
    lib.append_dict_str(&mut dict, "handle_token", &tok2);
    lib.append_dict_u32(&mut dict, "types", 1 | 2); // Monitor | Window
    lib.append_dict_u32(&mut dict, "cursor_mode", 2); // Embedded
    lib.append_dict_bool(&mut dict, "multiple", false);
    (lib.iter_close_container)(&mut args, &mut dict);

    let reply = (lib.conn_send_reply)(conn, call, 5000, &mut err);
    (lib.msg_unref)(call);
    if let Err(e) = lib.check_err(&mut err, "ScreenCast.SelectSources") {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err(e);
    }
    let req_path_2 = extract_object_path_reply(&lib, reply).unwrap_or(req_path_2);
    if !reply.is_null() {
        (lib.msg_unref)(reply);
    }
    let (code, resp_msg) =
        match lib.wait_portal_response(conn, &req_path_2, Duration::from_secs(10)) {
            Ok(r) => r,
            Err(e) => {
                close_portal_session(&lib, conn, &session_handle);
                (lib.conn_unref)(conn);
                return Err(e);
            }
        };
    (lib.msg_unref)(resp_msg);
    if code != 0 {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err("portal ScreenCast rejeitou SelectSources".to_owned());
    }

    // 3. Start (interactive picker)
    let tok3 = next_token("start");
    let req_path_3 = format!("/org/freedesktop/portal/desktop/request/{sender}/{tok3}");
    let parent_empty = c"".as_ptr();

    let call = (lib.msg_new_method_call)(
        c"org.freedesktop.portal.Desktop".as_ptr(),
        c"/org/freedesktop/portal/desktop".as_ptr(),
        c"org.freedesktop.portal.ScreenCast".as_ptr(),
        c"Start".as_ptr(),
    );
    let mut args = DBusMessageIter::default();
    let mut dict = DBusMessageIter::default();
    (lib.iter_init_append)(call, &mut args);
    (lib.iter_append_basic)(
        &mut args,
        DBUS_TYPE_OBJECT_PATH,
        (&sess_ptr as *const *const c_char).cast(),
    );
    (lib.iter_append_basic)(
        &mut args,
        DBUS_TYPE_STRING,
        (&parent_empty as *const *const c_char).cast(),
    );
    (lib.iter_open_container)(&mut args, DBUS_TYPE_ARRAY, c"{sv}".as_ptr(), &mut dict);
    lib.append_dict_str(&mut dict, "handle_token", &tok3);
    (lib.iter_close_container)(&mut args, &mut dict);

    let reply = (lib.conn_send_reply)(conn, call, 5000, &mut err);
    (lib.msg_unref)(call);
    if let Err(e) = lib.check_err(&mut err, "ScreenCast.Start") {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err(e);
    }
    let req_path_3 = extract_object_path_reply(&lib, reply).unwrap_or(req_path_3);
    if !reply.is_null() {
        (lib.msg_unref)(reply);
    }

    let (code, resp_msg) =
        match lib.wait_portal_response(conn, &req_path_3, Duration::from_secs(90)) {
            Ok(r) => r,
            Err(e) => {
                close_portal_session(&lib, conn, &session_handle);
                (lib.conn_unref)(conn);
                return Err(e);
            }
        };
    let parsed_stream = parse_start_streams(&lib, resp_msg);
    (lib.msg_unref)(resp_msg);
    if code == 1 {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err("compartilhamento cancelado no portal Wayland".to_owned());
    }
    if code != 0 {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err(format!("portal Wayland retornou erro ({code})"));
    }
    let Some((node_id, width, height)) = parsed_stream else {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err("portal Wayland não retornou nenhum stream PipeWire".to_owned());
    };

    // 4. OpenPipeWireRemote -> UNIX FD
    let call = (lib.msg_new_method_call)(
        c"org.freedesktop.portal.Desktop".as_ptr(),
        c"/org/freedesktop/portal/desktop".as_ptr(),
        c"org.freedesktop.portal.ScreenCast".as_ptr(),
        c"OpenPipeWireRemote".as_ptr(),
    );
    let mut args = DBusMessageIter::default();
    let mut dict = DBusMessageIter::default();
    (lib.iter_init_append)(call, &mut args);
    (lib.iter_append_basic)(
        &mut args,
        DBUS_TYPE_OBJECT_PATH,
        (&sess_ptr as *const *const c_char).cast(),
    );
    (lib.iter_open_container)(&mut args, DBUS_TYPE_ARRAY, c"{sv}".as_ptr(), &mut dict);
    (lib.iter_close_container)(&mut args, &mut dict);

    let reply = (lib.conn_send_reply)(conn, call, 5000, &mut err);
    (lib.msg_unref)(call);
    if let Err(e) = lib.check_err(&mut err, "ScreenCast.OpenPipeWireRemote") {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err(e);
    }
    let mut pw_fd: c_int = -1;
    if !reply.is_null() {
        let mut it = DBusMessageIter::default();
        if (lib.iter_init)(reply, &mut it) != 0
            && (lib.iter_get_arg_type)(&mut it) == DBUS_TYPE_UNIX_FD
        {
            (lib.iter_get_basic)(&mut it, (&mut pw_fd as *mut c_int).cast());
        }
        (lib.msg_unref)(reply);
    }
    if pw_fd < 0 {
        close_portal_session(&lib, conn, &session_handle);
        (lib.conn_unref)(conn);
        return Err("OpenPipeWireRemote não retornou descritor PipeWire".to_owned());
    }

    Ok((
        lib,
        conn,
        PortalSessionInfo {
            session_handle,
            node_id,
            pw_fd,
            width,
            height,
        },
    ))
}

unsafe fn extract_object_path_reply(lib: &DbusLib, reply: *mut c_void) -> Option<String> {
    if reply.is_null() {
        return None;
    }
    let mut it = DBusMessageIter::default();
    if (lib.iter_init)(reply, &mut it) != 0
        && (lib.iter_get_arg_type)(&mut it) == DBUS_TYPE_OBJECT_PATH
    {
        return lib.read_cstr(&mut it);
    }
    None
}

unsafe fn parse_create_session_handle(lib: &DbusLib, msg: *mut c_void) -> Option<String> {
    let mut it = DBusMessageIter::default();
    if (lib.iter_init)(msg, &mut it) == 0 {
        return None;
    }
    if (lib.iter_next)(&mut it) == 0 || (lib.iter_get_arg_type)(&mut it) != DBUS_TYPE_ARRAY {
        return None;
    }
    let mut arr = DBusMessageIter::default();
    (lib.iter_recurse)(&mut it, &mut arr);
    while (lib.iter_get_arg_type)(&mut arr) == DBUS_TYPE_DICT_ENTRY {
        let mut entry = DBusMessageIter::default();
        (lib.iter_recurse)(&mut arr, &mut entry);
        if (lib.iter_get_arg_type)(&mut entry) == DBUS_TYPE_STRING {
            let key = lib.read_cstr(&mut entry);
            if key.as_deref() == Some("session_handle")
                && (lib.iter_next)(&mut entry) != 0
                && (lib.iter_get_arg_type)(&mut entry) == DBUS_TYPE_VARIANT
            {
                let mut var = DBusMessageIter::default();
                (lib.iter_recurse)(&mut entry, &mut var);
                let t = (lib.iter_get_arg_type)(&mut var);
                if t == DBUS_TYPE_STRING || t == DBUS_TYPE_OBJECT_PATH {
                    return lib.read_cstr(&mut var);
                }
            }
        }
        (lib.iter_next)(&mut arr);
    }
    None
}

unsafe fn parse_start_streams(lib: &DbusLib, msg: *mut c_void) -> Option<(u32, u32, u32)> {
    let mut it = DBusMessageIter::default();
    if (lib.iter_init)(msg, &mut it) == 0 {
        return None;
    }
    if (lib.iter_next)(&mut it) == 0 || (lib.iter_get_arg_type)(&mut it) != DBUS_TYPE_ARRAY {
        return None;
    }
    let mut arr = DBusMessageIter::default();
    (lib.iter_recurse)(&mut it, &mut arr);
    while (lib.iter_get_arg_type)(&mut arr) == DBUS_TYPE_DICT_ENTRY {
        let mut entry = DBusMessageIter::default();
        (lib.iter_recurse)(&mut arr, &mut entry);
        let key = if (lib.iter_get_arg_type)(&mut entry) == DBUS_TYPE_STRING {
            lib.read_cstr(&mut entry)
        } else {
            None
        };
        if key.as_deref() == Some("streams")
            && (lib.iter_next)(&mut entry) != 0
            && (lib.iter_get_arg_type)(&mut entry) == DBUS_TYPE_VARIANT
        {
            let mut var = DBusMessageIter::default();
            (lib.iter_recurse)(&mut entry, &mut var);
            if (lib.iter_get_arg_type)(&mut var) == DBUS_TYPE_ARRAY {
                let mut streams = DBusMessageIter::default();
                (lib.iter_recurse)(&mut var, &mut streams);
                if (lib.iter_get_arg_type)(&mut streams) == DBUS_TYPE_STRUCT {
                    let mut st = DBusMessageIter::default();
                    (lib.iter_recurse)(&mut streams, &mut st);
                    if (lib.iter_get_arg_type)(&mut st) == DBUS_TYPE_UINT32 {
                        let node_id = lib.read_u32(&mut st);
                        let mut w = 1280u32;
                        let mut h = 720u32;
                        if (lib.iter_next)(&mut st) != 0
                            && (lib.iter_get_arg_type)(&mut st) == DBUS_TYPE_ARRAY
                        {
                            let mut props = DBusMessageIter::default();
                            (lib.iter_recurse)(&mut st, &mut props);
                            while (lib.iter_get_arg_type)(&mut props) == DBUS_TYPE_DICT_ENTRY {
                                let mut pe = DBusMessageIter::default();
                                (lib.iter_recurse)(&mut props, &mut pe);
                                if (lib.iter_get_arg_type)(&mut pe) == DBUS_TYPE_STRING
                                    && lib.read_cstr(&mut pe).as_deref() == Some("size")
                                    && (lib.iter_next)(&mut pe) != 0
                                    && (lib.iter_get_arg_type)(&mut pe) == DBUS_TYPE_VARIANT
                                {
                                    let mut sv = DBusMessageIter::default();
                                    (lib.iter_recurse)(&mut pe, &mut sv);
                                    if (lib.iter_get_arg_type)(&mut sv) == DBUS_TYPE_STRUCT {
                                        let mut sz = DBusMessageIter::default();
                                        (lib.iter_recurse)(&mut sv, &mut sz);
                                        if (lib.iter_get_arg_type)(&mut sz) == DBUS_TYPE_INT32 {
                                            let rw = lib.read_i32(&mut sz);
                                            if (lib.iter_next)(&mut sz) != 0
                                                && (lib.iter_get_arg_type)(&mut sz)
                                                    == DBUS_TYPE_INT32
                                            {
                                                let rh = lib.read_i32(&mut sz);
                                                if rw > 0 && rh > 0 {
                                                    w = rw as u32;
                                                    h = rh as u32;
                                                }
                                            }
                                        }
                                    }
                                }
                                (lib.iter_next)(&mut props);
                            }
                        }
                        return Some((node_id, w, h));
                    }
                }
            }
        }
        (lib.iter_next)(&mut arr);
    }
    None
}

unsafe fn close_portal_session(lib: &DbusLib, conn: *mut c_void, session_handle: &str) {
    let Ok(c_path) = CString::new(session_handle) else {
        return;
    };
    let call = (lib.msg_new_method_call)(
        c"org.freedesktop.portal.Desktop".as_ptr(),
        c_path.as_ptr(),
        c"org.freedesktop.portal.Session".as_ptr(),
        c"Close".as_ptr(),
    );
    if !call.is_null() {
        let mut err = DBusError {
            name: null(),
            message: null(),
            dummy: 0,
            padding1: null(),
        };
        (lib.error_init)(&mut err);
        let reply = (lib.conn_send_reply)(conn, call, 1000, &mut err);
        if !reply.is_null() {
            (lib.msg_unref)(reply);
        }
        (lib.error_free)(&mut err);
        (lib.msg_unref)(call);
    }
}

/// Active Wayland ScreenCast + PipeWire capturer backed by `gst-launch-1.0`.
pub struct WaylandCapturer {
    lib: DbusLib,
    conn: *mut c_void,
    session_handle: String,
    pw_fd: c_int,
    child: Child,
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Vec<u8>>>>,
    reader: Option<JoinHandle<()>>,
    out_w: u32,
    out_h: u32,
}

// SAFETY: `WaylandCapturer` owns its D-Bus connection handle and child process
// exclusively and is moved to the single screen-capture thread.
unsafe impl Send for WaylandCapturer {}

impl WaylandCapturer {
    pub fn open(max_height: u32) -> Result<Self, String> {
        // SAFETY: dynamic `libdbus-1.so.3` negotiation with `xdg-desktop-portal`.
        let (lib, conn, info) = unsafe { negotiate_portal_screencast()? };
        let (out_w, out_h) = fit_dimensions(info.width, info.height, max_height);

        // Allow child `gst-launch-1.0` to inherit `pw_fd`.
        unsafe {
            let flags = fcntl(info.pw_fd, F_GETFD);
            if flags >= 0 {
                fcntl(info.pw_fd, F_SETFD, flags & !FD_CLOEXEC);
            }
        }

        let caps = format!("video/x-raw,format=RGB,width={out_w},height={out_h}");
        let mut child = Command::new("gst-launch-1.0")
            .args([
                "-q",
                "pipewiresrc",
                &format!("fd={}", info.pw_fd),
                &format!("path={}", info.node_id),
                "do-timestamp=true",
                "!",
                "videoconvert",
                "!",
                "videoscale",
                "!",
                &caps,
                "!",
                "fdsink",
                "fd=1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                unsafe {
                    close(info.pw_fd);
                    close_portal_session(&lib, conn, &info.session_handle);
                    (lib.conn_unref)(conn);
                }
                format!("gst-launch-1.0 indisponível para PipeWire ({e})")
            })?;

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            unsafe {
                close(info.pw_fd);
                close_portal_session(&lib, conn, &info.session_handle);
                (lib.conn_unref)(conn);
            }
            return Err("stdout do pipewiresrc indisponível".to_owned());
        };

        let frame_bytes = (out_w as usize) * (out_h as usize) * 3;
        let stop = Arc::new(AtomicBool::new(false));
        let latest: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
        let stop_c = stop.clone();
        let latest_c = latest.clone();

        let reader = std::thread::Builder::new()
            .name("cpx-wayland-pw-rx".to_owned())
            .spawn(move || {
                let mut buf = vec![0u8; frame_bytes];
                while !stop_c.load(Ordering::Relaxed) {
                    if stdout.read_exact(&mut buf).is_err() {
                        break;
                    }
                    if let Ok(mut slot) = latest_c.lock() {
                        match slot.as_mut() {
                            Some(prev) if prev.len() == buf.len() => prev.copy_from_slice(&buf),
                            _ => *slot = Some(buf.clone()),
                        }
                    }
                }
            })
            .ok();

        Ok(Self {
            lib,
            conn,
            session_handle: info.session_handle,
            pw_fd: info.pw_fd,
            child,
            stop,
            latest,
            reader,
            out_w,
            out_h,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.out_w, self.out_h)
    }

    pub fn capture_rgb(
        &mut self,
        dst_w: usize,
        dst_h: usize,
        rgb_out: &mut Vec<u8>,
    ) -> Result<(), String> {
        let guard = self
            .latest
            .lock()
            .map_err(|_| "lock pipewire falhou".to_owned())?;
        let Some(src) = guard.as_ref() else {
            return Err("aguardando primeiro quadro do PipeWire".to_owned());
        };
        let expected = dst_w * dst_h * 3;
        if src.len() == expected {
            rgb_out.resize(expected, 0);
            rgb_out.copy_from_slice(src);
            return Ok(());
        }
        // Fallback nearest-neighbor scale if caller requested different dimensions.
        let src_w = self.out_w as usize;
        let src_h = self.out_h as usize;
        rgb_out.resize(expected, 0);
        for y in 0..dst_h {
            let sy = (y * src_h) / dst_h.max(1);
            for x in 0..dst_w {
                let sx = (x * src_w) / dst_w.max(1);
                let si = (sy * src_w + sx) * 3;
                let di = (y * dst_w + x) * 3;
                rgb_out[di..di + 3].copy_from_slice(&src[si..si + 3]);
            }
        }
        Ok(())
    }
}

impl Drop for WaylandCapturer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(t) = self.reader.take() {
            let _ = t.join();
        }
        unsafe {
            if self.pw_fd >= 0 {
                close(self.pw_fd);
            }
            close_portal_session(&self.lib, self.conn, &self.session_handle);
            (self.lib.conn_unref)(self.conn);
        }
    }
}
