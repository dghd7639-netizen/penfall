//! Accessibility (AX) and Core Foundation bindings shared by the macOS features that
//! read or move the user's keyboard focus.

use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
use std::ffi::c_void;

pub(crate) type CFTypeRef = *const c_void;
pub(crate) type AXUIElementRef = *const c_void;

#[repr(C)]
pub(crate) struct CFRange {
    pub(crate) location: isize,
    pub(crate) length: isize,
}

pub(crate) const K_AX_ERROR_SUCCESS: i32 = 0;
/// The element no longer exists: its window, tab or app was closed.
pub(crate) const K_AX_ERROR_INVALID_UI_ELEMENT: i32 = -25202;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
/// Bundle identifiers and similar short values; field text has its own limit.
const MAX_IDENTIFIER_UTF16: isize = 1024;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    pub(crate) fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    pub(crate) fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    pub(crate) fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> i32;
    pub(crate) fn AXUIElementCopyParameterizedAttributeValue(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    pub(crate) fn AXValueCreate(value_type: u32, value: *const c_void) -> CFTypeRef;
    pub(crate) fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    pub(crate) fn AXUIElementGetTypeID() -> usize;
    pub(crate) fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFTypeRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXUIElementPerformAction(element: AXUIElementRef, action: CFTypeRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout_seconds: f32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub(crate) fn CFStringCreateWithBytes(
        allocator: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> CFTypeRef;
    pub(crate) fn CFStringGetTypeID() -> usize;
    pub(crate) fn CFAttributedStringGetTypeID() -> usize;
    pub(crate) fn CFAttributedStringGetString(value: CFTypeRef) -> CFTypeRef;
    pub(crate) fn CFNumberGetTypeID() -> usize;
    pub(crate) fn CFNumberGetValue(number: CFTypeRef, number_type: isize, value: *mut c_void)
        -> u8;
    pub(crate) fn CFArrayGetTypeID() -> usize;
    pub(crate) fn CFArrayGetCount(array: CFTypeRef) -> isize;
    pub(crate) fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    pub(crate) fn CFRetain(value: CFTypeRef) -> CFTypeRef;
    pub(crate) fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub(crate) fn CFStringGetLength(string: CFTypeRef) -> isize;
    pub(crate) fn CFStringGetCharacters(string: CFTypeRef, range: CFRange, buffer: *mut u16);
    pub(crate) fn CFRelease(cf: CFTypeRef);
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
    pub(crate) static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;
}

/// An owned AXUIElement; AX calls on it are safe from any thread.
pub(crate) struct Element(pub(crate) AXUIElementRef);

unsafe impl Send for Element {}
unsafe impl Sync for Element {}

impl Drop for Element {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

/// Two handles to the same UI element compare equal even when the app handed out
/// separate objects for it.
impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        unsafe { CFEqual(self.0, other.0) != 0 }
    }
}

impl Element {
    pub(crate) fn application(pid: i32) -> Option<Self> {
        let element = unsafe { AXUIElementCreateApplication(pid) };
        (!element.is_null()).then(|| Self(element))
    }

    pub(crate) fn system_wide() -> Option<Self> {
        let element = unsafe { AXUIElementCreateSystemWide() };
        (!element.is_null()).then(|| Self(element))
    }

    /// A hung app would otherwise block each call for the system default of 6 s.
    pub(crate) fn set_messaging_timeout(&self, seconds: f32) {
        unsafe {
            let _ = AXUIElementSetMessagingTimeout(self.0, seconds);
        }
    }

    pub(crate) fn element_attribute(&self, name: &str) -> Result<Element, i32> {
        unsafe {
            let value = copy_attribute(self.0, name)?;
            if CFGetTypeID(value) == AXUIElementGetTypeID() {
                Ok(Element(value))
            } else {
                CFRelease(value);
                Err(-1)
            }
        }
    }

    pub(crate) fn children(&self, limit: usize) -> Vec<Element> {
        unsafe {
            let Ok(array) = copy_attribute(self.0, "AXChildren") else {
                return Vec::new();
            };
            let mut children = Vec::new();
            if CFGetTypeID(array) == CFArrayGetTypeID() {
                for index in 0..CFArrayGetCount(array).min(limit as isize) {
                    let child = CFArrayGetValueAtIndex(array, index);
                    if !child.is_null() && CFGetTypeID(child) == AXUIElementGetTypeID() {
                        children.push(Element(CFRetain(child)));
                    }
                }
            }
            CFRelease(array);
            children
        }
    }

    pub(crate) fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        (unsafe { AXUIElementGetPid(self.0, &mut pid) } == K_AX_ERROR_SUCCESS && pid > 0)
            .then_some(pid)
    }

    pub(crate) fn role(&self) -> Result<String, i32> {
        unsafe {
            let value = copy_attribute(self.0, "AXRole")?;
            let role = read_cf_string(value, MAX_IDENTIFIER_UTF16);
            CFRelease(value);
            role.ok_or(-1)
        }
    }

    /// True once the window, tab or app holding this element has gone away.
    pub(crate) fn is_gone(&self) -> bool {
        matches!(self.role(), Err(K_AX_ERROR_INVALID_UI_ELEMENT))
    }

    pub(crate) fn bool_attribute(&self, name: &str) -> Option<bool> {
        unsafe {
            let value = copy_attribute(self.0, name).ok()?;
            let flag =
                (CFGetTypeID(value) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(value) != 0);
            CFRelease(value);
            flag
        }
    }

    pub(crate) fn set_bool(&self, name: &str, value: bool) -> i32 {
        unsafe {
            let flag = if value {
                kCFBooleanTrue
            } else {
                kCFBooleanFalse
            };
            self.set_attribute(name, flag)
        }
    }

    /// Any attribute value, kept as is to be written back later.
    pub(crate) fn value_attribute(&self, name: &str) -> Option<CfValue> {
        unsafe { copy_attribute(self.0, name).ok().map(CfValue) }
    }

    pub(crate) fn set_value(&self, name: &str, value: &CfValue) -> i32 {
        unsafe { self.set_attribute(name, value.0) }
    }

    pub(crate) fn perform(&self, action: &str) -> i32 {
        unsafe {
            let action = cf_string(action);
            if action.is_null() {
                return -1;
            }
            let code = AXUIElementPerformAction(self.0, action);
            CFRelease(action);
            code
        }
    }

    unsafe fn set_attribute(&self, name: &str, value: CFTypeRef) -> i32 {
        let attribute = cf_string(name);
        if attribute.is_null() {
            return -1;
        }
        let code = AXUIElementSetAttributeValue(self.0, attribute, value);
        CFRelease(attribute);
        code
    }
}

/// An owned Core Foundation value.
pub(crate) struct CfValue(CFTypeRef);

unsafe impl Send for CfValue {}
unsafe impl Sync for CfValue {}

impl Drop for CfValue {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

/// The frontmost app's process id and bundle identifier.
pub(crate) fn frontmost_application() -> Option<(i32, Option<String>)> {
    autoreleasepool(|_| unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let app: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if app.is_null() {
            return None;
        }
        let pid: i32 = msg_send![app, processIdentifier];
        if pid <= 0 {
            return None;
        }
        let bundle: *mut AnyObject = msg_send![app, bundleIdentifier];
        let bundle_id = if bundle.is_null() {
            None
        } else {
            read_cf_string(bundle.cast(), MAX_IDENTIFIER_UTF16)
        };
        Some((pid, bundle_id))
    })
}

/// The element that keyboard input goes to right now, in whichever app holds it.
pub(crate) fn keyboard_focus() -> Option<Element> {
    Element::system_wide()?
        .element_attribute("AXFocusedUIElement")
        .ok()
}

/// Reads a (possibly attributed) string of at most `max_utf16` code units.
pub(crate) unsafe fn read_cf_string(value: CFTypeRef, max_utf16: isize) -> Option<String> {
    let string = if CFGetTypeID(value) == CFAttributedStringGetTypeID() {
        CFAttributedStringGetString(value)
    } else if CFGetTypeID(value) == CFStringGetTypeID() {
        value
    } else {
        return None;
    };
    let length = CFStringGetLength(string);
    if !(0..=max_utf16).contains(&length) {
        return None;
    }
    let mut buffer = vec![0u16; length as usize];
    CFStringGetCharacters(
        string,
        CFRange {
            location: 0,
            length,
        },
        buffer.as_mut_ptr(),
    );
    Some(String::from_utf16_lossy(&buffer))
}

pub(crate) unsafe fn cf_string(text: &str) -> CFTypeRef {
    CFStringCreateWithBytes(
        std::ptr::null(),
        text.as_ptr(),
        text.len() as isize,
        K_CF_STRING_ENCODING_UTF8,
        0,
    )
}

/// Returns an owned value, or the AX error code.
pub(crate) unsafe fn copy_attribute(element: AXUIElementRef, name: &str) -> Result<CFTypeRef, i32> {
    let attribute = cf_string(name);
    if attribute.is_null() {
        return Err(-1);
    }
    let mut value: CFTypeRef = std::ptr::null();
    let status = AXUIElementCopyAttributeValue(element, attribute, &mut value);
    CFRelease(attribute);
    match status {
        K_AX_ERROR_SUCCESS if !value.is_null() => Ok(value),
        K_AX_ERROR_SUCCESS => Err(-1),
        code => Err(code),
    }
}
