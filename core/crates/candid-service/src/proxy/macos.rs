//! CoreFoundation, SystemConfiguration and CFNetwork through `dlopen`, resolved once per process.
use super::Route;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

type Ref = *const c_void;
const UTF8: u32 = 0x0800_0100;
const SINT32: isize = 3;

struct Api {
    string_create: unsafe extern "C" fn(Ref, *const u8, isize, u32, u8) -> Ref,
    string_get: unsafe extern "C" fn(Ref, *mut c_char, isize, u32) -> u8,
    string_type: unsafe extern "C" fn() -> usize,
    type_of: unsafe extern "C" fn(Ref) -> usize,
    release: unsafe extern "C" fn(Ref),
    equal: unsafe extern "C" fn(Ref, Ref) -> u8,
    url_create: unsafe extern "C" fn(Ref, *const u8, isize, u32, Ref) -> Ref,
    array_count: unsafe extern "C" fn(Ref) -> isize,
    array_get: unsafe extern "C" fn(Ref, isize) -> Ref,
    dict_get: unsafe extern "C" fn(Ref, Ref) -> Ref,
    number_get: unsafe extern "C" fn(Ref, isize, *mut c_void) -> u8,
    pref_copy: unsafe extern "C" fn(Ref, Ref) -> Ref,
    sc_proxies: Option<unsafe extern "C" fn(Ref) -> Ref>,
    copy_proxies_for_url: Option<unsafe extern "C" fn(Ref, Ref) -> Ref>,
    keys: Option<[Ref; 7]>,
}

// SAFETY: the function pointers and the immutable CFString constants are valid for the life of the process.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

unsafe fn open(path: &str) -> *mut c_void {
    let c = CString::new(path).unwrap_or_default();
    libc::dlopen(c.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL)
}

unsafe fn sym(lib: *mut c_void, name: &str) -> *mut c_void {
    if lib.is_null() {
        return std::ptr::null_mut();
    }
    let c = CString::new(name).unwrap_or_default();
    libc::dlsym(lib, c.as_ptr())
}

macro_rules! func {
    ($lib:expr, $name:literal) => {{
        let p = sym($lib, $name);
        if p.is_null() {
            return None;
        }
        std::mem::transmute::<*mut c_void, _>(p)
    }};
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let cf = open("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation");
        if cf.is_null() {
            return None;
        }
        let sc = open("/System/Library/Frameworks/SystemConfiguration.framework/SystemConfiguration");
        let net = open("/System/Library/Frameworks/CFNetwork.framework/CFNetwork");
        let sc_proxies = sym(sc, "SCDynamicStoreCopyProxies");
        let copy = sym(net, "CFNetworkCopyProxiesForURL");
        let mut keys = [std::ptr::null(); 7];
        let names = ["kCFProxyTypeKey", "kCFProxyHostNameKey", "kCFProxyPortNumberKey", "kCFProxyTypeNone", "kCFProxyTypeHTTP", "kCFProxyTypeHTTPS", "kCFProxyTypeSOCKS"];
        let mut all = true;
        for (i, n) in names.iter().enumerate() {
            let p = sym(net, n) as *const Ref;
            if p.is_null() {
                all = false;
                break;
            }
            keys[i] = *p;
        }
        Some(Api {
            string_create: func!(cf, "CFStringCreateWithBytes"),
            string_get: func!(cf, "CFStringGetCString"),
            string_type: func!(cf, "CFStringGetTypeID"),
            type_of: func!(cf, "CFGetTypeID"),
            release: func!(cf, "CFRelease"),
            equal: func!(cf, "CFEqual"),
            url_create: func!(cf, "CFURLCreateWithBytes"),
            array_count: func!(cf, "CFArrayGetCount"),
            array_get: func!(cf, "CFArrayGetValueAtIndex"),
            dict_get: func!(cf, "CFDictionaryGetValue"),
            number_get: func!(cf, "CFNumberGetValue"),
            pref_copy: func!(cf, "CFPreferencesCopyAppValue"),
            sc_proxies: (!sc_proxies.is_null()).then(|| std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Ref) -> Ref>(sc_proxies)),
            copy_proxies_for_url: (!copy.is_null()).then(|| std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Ref, Ref) -> Ref>(copy)),
            keys: all.then_some(keys),
        })
    })
    .as_ref()
}

/// Owned CF object, released on drop.
struct Owned<'a>(Ref, &'a Api);

impl Drop for Owned<'_> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference from a Create/Copy call.
            unsafe { (self.1.release)(self.0) }
        }
    }
}

fn cfstr<'a>(api: &'a Api, s: &str) -> Owned<'a> {
    // SAFETY: bytes and length describe a valid UTF-8 buffer.
    Owned(unsafe { (api.string_create)(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) }, api)
}

fn to_string(api: &Api, value: Ref) -> Option<String> {
    // SAFETY: value is a live CF object; the buffer length is passed.
    unsafe {
        if value.is_null() || (api.type_of)(value) != (api.string_type)() {
            return None;
        }
        let mut buf = vec![0 as c_char; 1024];
        if (api.string_get)(value, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 {
            return None;
        }
        Some(std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

/// A string value from another app's preferences (CFPreferences, current user, any host).
pub fn app_preference(domain: &str, key: &str) -> Option<String> {
    let api = api()?;
    let (k, d) = (cfstr(api, key), cfstr(api, domain));
    // SAFETY: both arguments are live CFStrings; the result is a +1 reference or NULL.
    let value = Owned(unsafe { (api.pref_copy)(k.0, d.0) }, api);
    to_string(api, value.0)
}

fn cfnetwork_route(url: &str) -> Option<Route> {
    let api = api()?;
    let keys = api.keys?;
    let [type_key, host_key, port_key, _none, http, https, socks] = keys;
    // SAFETY: every CF call below receives live objects created or copied here; results are released by Owned,
    // values read from containers are borrowed (Get rule) while the container lives.
    unsafe {
        let settings = Owned((api.sc_proxies?)(std::ptr::null()), api);
        if settings.0.is_null() {
            return None;
        }
        let cfurl = Owned((api.url_create)(std::ptr::null(), url.as_ptr(), url.len() as isize, UTF8, std::ptr::null()), api);
        if cfurl.0.is_null() {
            return None;
        }
        let list = Owned((api.copy_proxies_for_url?)(cfurl.0, settings.0), api);
        if list.0.is_null() || (api.array_count)(list.0) == 0 {
            return None;
        }
        let first = (api.array_get)(list.0, 0);
        let kind = (api.dict_get)(first, type_key);
        let is = |t: Ref| !kind.is_null() && (api.equal)(kind, t) != 0;
        let host = to_string(api, (api.dict_get)(first, host_key));
        let mut port: i32 = 0;
        let number = (api.dict_get)(first, port_key);
        if !number.is_null() {
            (api.number_get)(number, SINT32, &mut port as *mut i32 as *mut c_void);
        }
        match host {
            Some(host) if is(http) || is(https) => Some(Route::Http { host, port: if port > 0 { port as u16 } else { 80 } }),
            Some(host) if is(socks) => Some(Route::Socks { host, port: if port > 0 { port as u16 } else { 1080 } }),
            _ => Some(Route::Direct),
        }
    }
}


pub(super) fn route(url: &str) -> Route {
    // Let CFNetwork apply macOS exceptions, including the loopback hosts the App would bypass.
    cfnetwork_route(url).unwrap_or(Route::Direct)
}
