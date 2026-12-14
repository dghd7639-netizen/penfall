//! Temporarily mutes or ducks system audio output while recording so music,
//! videos, or podcasts do not distract the speaker or bleed into the mic,
//! restoring the original state immediately when recording stops or aborts.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

/// Duck ratio applied to the current output volume (capped at 15% scalar).
const DUCK_VOLUME_MULTIPLIER: f32 = 0.20;
const DUCK_VOLUME_MAX: f32 = 0.15;
/// Skip ducking when volume is already practically silent so we never bump it up.
const DUCK_VOLUME_MIN_CURRENT: f32 = 0.03;
/// Tolerance when checking whether the user manually moved the volume slider mid-recording.
const VOLUME_OVERRIDE_EPSILON: f32 = 0.03;

/// How system audio output is handled while a dictation recording is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingAudioBehavior {
    Off,
    Duck,
    Mute,
}

impl RecordingAudioBehavior {
    pub const DEFAULT_ID: &'static str = "mute";

    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Duck => "duck",
            Self::Mute => "mute",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "off" => Some(Self::Off),
            "duck" => Some(Self::Duck),
            "mute" => Some(Self::Mute),
            _ => None,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Duck => 1,
            Self::Mute => 2,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Off,
            1 => Self::Duck,
            _ => Self::Mute,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SavedOutputState {
    MutedElements {
        device_id: u32,
        elements: Vec<u32>,
    },
    VirtualMainVolume {
        device_id: u32,
        previous_volume: f32,
        applied_volume: f32,
    },
    ChannelVolumes {
        device_id: u32,
        /// `(element, previous_volume, applied_volume)`
        channels: Vec<(u32, f32, f32)>,
    },
}

pub(crate) trait OutputAudioBackend: Send + Sync {
    fn default_output_device(&self) -> Option<u32>;
    fn get_mute(&self, device_id: u32, element: u32) -> Option<bool>;
    fn set_mute(&self, device_id: u32, element: u32, muted: bool) -> bool;
    fn get_virtual_main_volume(&self, device_id: u32) -> Option<f32>;
    fn set_virtual_main_volume(&self, device_id: u32, volume: f32) -> bool;
    fn get_channel_volume(&self, device_id: u32, element: u32) -> Option<f32>;
    fn set_channel_volume(&self, device_id: u32, element: u32, volume: f32) -> bool;
}

fn duck_target_volume(current: f32) -> Option<f32> {
    if !current.is_finite() || current <= DUCK_VOLUME_MIN_CURRENT {
        return None;
    }
    let target = (current * DUCK_VOLUME_MULTIPLIER).min(DUCK_VOLUME_MAX);
    (target < current).then_some(target)
}

fn device_is_already_muted(backend: &dyn OutputAudioBackend, device_id: u32) -> bool {
    if let Some(muted) = backend.get_mute(device_id, 0) {
        return muted;
    }
    let ch1 = backend.get_mute(device_id, 1);
    let ch2 = backend.get_mute(device_id, 2);
    match (ch1, ch2) {
        (Some(a), Some(b)) => a && b,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => false,
    }
}

fn try_apply_hardware_mute(
    backend: &dyn OutputAudioBackend,
    device_id: u32,
) -> Option<SavedOutputState> {
    if let Some(false) = backend.get_mute(device_id, 0) {
        if backend.set_mute(device_id, 0, true) {
            return Some(SavedOutputState::MutedElements {
                device_id,
                elements: vec![0],
            });
        }
    }
    let mut muted_channels = Vec::new();
    for element in [1u32, 2u32] {
        if let Some(false) = backend.get_mute(device_id, element) {
            if backend.set_mute(device_id, element, true) {
                muted_channels.push(element);
            }
        }
    }
    if !muted_channels.is_empty() {
        return Some(SavedOutputState::MutedElements {
            device_id,
            elements: muted_channels,
        });
    }
    None
}

fn try_apply_volume_level(
    backend: &dyn OutputAudioBackend,
    device_id: u32,
    compute_target: impl Fn(f32) -> Option<f32>,
) -> Option<SavedOutputState> {
    if let Some(current) = backend.get_virtual_main_volume(device_id) {
        let target = compute_target(current)?;
        if backend.set_virtual_main_volume(device_id, target) {
            return Some(SavedOutputState::VirtualMainVolume {
                device_id,
                previous_volume: current,
                applied_volume: target,
            });
        }
    }
    if let Some(current) = backend.get_channel_volume(device_id, 0) {
        if let Some(target) = compute_target(current) {
            if backend.set_channel_volume(device_id, 0, target) {
                return Some(SavedOutputState::ChannelVolumes {
                    device_id,
                    channels: vec![(0, current, target)],
                });
            }
        }
    }
    let mut channels = Vec::new();
    for element in [1u32, 2u32] {
        if let Some(current) = backend.get_channel_volume(device_id, element) {
            if let Some(target) = compute_target(current) {
                if backend.set_channel_volume(device_id, element, target) {
                    channels.push((element, current, target));
                }
            }
        }
    }
    if !channels.is_empty() {
        return Some(SavedOutputState::ChannelVolumes {
            device_id,
            channels,
        });
    }
    None
}

fn apply_behavior(
    backend: &dyn OutputAudioBackend,
    behavior: RecordingAudioBehavior,
) -> Option<SavedOutputState> {
    if behavior == RecordingAudioBehavior::Off {
        return None;
    }
    let device_id = backend.default_output_device()?;
    if device_is_already_muted(backend, device_id) {
        return None;
    }

    match behavior {
        RecordingAudioBehavior::Off => None,
        RecordingAudioBehavior::Mute => {
            if let Some(saved) = try_apply_hardware_mute(backend, device_id) {
                return Some(saved);
            }
            // Fallback for output devices (e.g., certain USB/HDMI interfaces) that
            // expose volume control without a dedicated hardware mute property.
            try_apply_volume_level(backend, device_id, |current| {
                (current > 0.001).then_some(0.0)
            })
        }
        RecordingAudioBehavior::Duck => {
            if let Some(saved) = try_apply_volume_level(backend, device_id, duck_target_volume) {
                return Some(saved);
            }
            // If the device has no adjustable volume, fall back to hardware mute.
            try_apply_hardware_mute(backend, device_id)
        }
    }
}

fn restore_saved_state(backend: &dyn OutputAudioBackend, saved: SavedOutputState) {
    match saved {
        SavedOutputState::MutedElements {
            device_id,
            elements,
        } => {
            for element in elements {
                if backend.get_mute(device_id, element) == Some(true) {
                    let _ = backend.set_mute(device_id, element, false);
                }
            }
        }
        SavedOutputState::VirtualMainVolume {
            device_id,
            previous_volume,
            applied_volume,
        } => {
            if let Some(current) = backend.get_virtual_main_volume(device_id) {
                if (current - applied_volume).abs() <= VOLUME_OVERRIDE_EPSILON {
                    let _ = backend.set_virtual_main_volume(device_id, previous_volume);
                }
            }
        }
        SavedOutputState::ChannelVolumes {
            device_id,
            channels,
        } => {
            for (element, previous, applied) in channels {
                if let Some(current) = backend.get_channel_volume(device_id, element) {
                    if (current - applied).abs() <= VOLUME_OVERRIDE_EPSILON {
                        let _ = backend.set_channel_volume(device_id, element, previous);
                    }
                }
            }
        }
    }
}

struct SessionState {
    active_token: Option<u64>,
    saved: Option<SavedOutputState>,
}

struct OutputController {
    next_token: AtomicU64,
    behavior: AtomicU8,
    session: Mutex<SessionState>,
}

impl OutputController {
    const fn new() -> Self {
        Self {
            next_token: AtomicU64::new(1),
            behavior: AtomicU8::new(2), // RecordingAudioBehavior::Mute
            session: Mutex::new(SessionState {
                active_token: None,
                saved: None,
            }),
        }
    }

    fn set_behavior(&self, behavior: RecordingAudioBehavior) {
        self.behavior.store(behavior.as_u8(), Ordering::SeqCst);
    }

    fn behavior(&self) -> RecordingAudioBehavior {
        RecordingAudioBehavior::from_u8(self.behavior.load(Ordering::SeqCst))
    }

    fn begin_session(&self, backend: &dyn OutputAudioBackend) -> u64 {
        let token = self.next_token.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(previous) = guard.saved.take() {
            restore_saved_state(backend, previous);
        }
        guard.active_token = Some(token);
        token
    }

    fn engage_for_session(&self, token: u64, backend: &dyn OutputAudioBackend) {
        let behavior = self.behavior();
        if behavior == RecordingAudioBehavior::Off {
            return;
        }
        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if guard.active_token != Some(token) || guard.saved.is_some() {
            return;
        }
        let saved = apply_behavior(backend, behavior);
        if saved.is_some() {
            tracing::debug!(
                "Applied recording audio output behavior ({})",
                behavior.id()
            );
        }
        guard.saved = saved;
    }

    fn end_session(&self, backend: &dyn OutputAudioBackend) {
        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        guard.active_token = None;
        if let Some(saved) = guard.saved.take() {
            restore_saved_state(backend, saved);
            tracing::debug!("Restored system audio output after recording");
        }
    }
}

static CONTROLLER: OutputController = OutputController::new();

/// Selects the configured recording audio behavior; unknown values fall back to the default.
pub fn set_behavior(id: &str) {
    let behavior = RecordingAudioBehavior::from_id(id).unwrap_or(RecordingAudioBehavior::Mute);
    CONTROLLER.set_behavior(behavior);
}

/// Starts a tracked recording session and returns its generation token.
pub fn begin_recording_session() -> u64 {
    CONTROLLER.begin_session(&platform::PlatformBackend)
}

/// Applies mute/duck for `token` only if that recording session is still active.
pub fn engage_for_session(token: u64) {
    CONTROLLER.engage_for_session(token, &platform::PlatformBackend);
}

/// Ends the active recording session (if any) and restores system audio output immediately.
pub fn end_recording_session() {
    CONTROLLER.end_session(&platform::PlatformBackend);
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;

    use super::OutputAudioBackend;

    type AudioObjectID = u32;
    type AudioObjectPropertySelector = u32;
    type AudioObjectPropertyScope = u32;
    type AudioObjectPropertyElement = u32;
    type OSStatus = i32;

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"dOut");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: AudioObjectPropertyScope =
        u32::from_be_bytes(*b"glob");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: AudioObjectPropertyScope =
        u32::from_be_bytes(*b"outp");
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: AudioObjectPropertyElement = 0;
    const K_AUDIO_DEVICE_PROPERTY_MUTE: AudioObjectPropertySelector = u32::from_be_bytes(*b"mute");
    const K_AUDIO_DEVICE_PROPERTY_VOLUME_SCALAR: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"volm");
    const K_AUDIO_HARDWARE_SERVICE_PROPERTY_VIRTUAL_MAIN_VOLUME: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"vmvc");

    #[repr(C)]
    struct AudioObjectPropertyAddress {
        m_selector: AudioObjectPropertySelector,
        m_scope: AudioObjectPropertyScope,
        m_element: AudioObjectPropertyElement,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectHasProperty(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
        ) -> u8;
        fn AudioObjectIsPropertySettable(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            out_is_settable: *mut u8,
        ) -> OSStatus;
        fn AudioObjectGetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> OSStatus;
        fn AudioObjectSetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            in_data_size: u32,
            in_data: *const c_void,
        ) -> OSStatus;
    }

    #[link(name = "AudioToolbox", kind = "framework")]
    extern "C" {
        fn AudioHardwareServiceHasProperty(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
        ) -> u8;
        fn AudioHardwareServiceIsPropertySettable(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            out_is_settable: *mut u8,
        ) -> OSStatus;
        fn AudioHardwareServiceGetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> OSStatus;
        fn AudioHardwareServiceSetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            in_data_size: u32,
            in_data: *const c_void,
        ) -> OSStatus;
    }

    fn is_settable(object_id: AudioObjectID, address: &AudioObjectPropertyAddress) -> bool {
        // SAFETY: `address` points to a valid stack struct and `settable` is a valid out pointer.
        unsafe {
            if AudioObjectHasProperty(object_id, address) == 0 {
                return false;
            }
            let mut settable: u8 = 0;
            AudioObjectIsPropertySettable(object_id, address, &mut settable) == 0 && settable != 0
        }
    }

    fn get_u32(object_id: AudioObjectID, address: &AudioObjectPropertyAddress) -> Option<u32> {
        // SAFETY: `value` is initialized and `size` matches its exact byte size.
        unsafe {
            if AudioObjectHasProperty(object_id, address) == 0 {
                return None;
            }
            let mut value: u32 = 0;
            let mut size = size_of::<u32>() as u32;
            let status = AudioObjectGetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                &mut size,
                (&mut value as *mut u32).cast::<c_void>(),
            );
            (status == 0).then_some(value)
        }
    }

    fn set_u32(object_id: AudioObjectID, address: &AudioObjectPropertyAddress, value: u32) -> bool {
        if !is_settable(object_id, address) {
            return false;
        }
        // SAFETY: `value` lives across the call and `size` matches its exact byte size.
        unsafe {
            AudioObjectSetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                size_of::<u32>() as u32,
                (&value as *const u32).cast::<c_void>(),
            ) == 0
        }
    }

    fn get_f32(object_id: AudioObjectID, address: &AudioObjectPropertyAddress) -> Option<f32> {
        // SAFETY: `value` is initialized and `size` matches its exact byte size.
        unsafe {
            if AudioObjectHasProperty(object_id, address) == 0 {
                return None;
            }
            let mut value: f32 = 0.0;
            let mut size = size_of::<f32>() as u32;
            let status = AudioObjectGetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                &mut size,
                (&mut value as *mut f32).cast::<c_void>(),
            );
            (status == 0 && value.is_finite()).then_some(value)
        }
    }

    fn set_f32(object_id: AudioObjectID, address: &AudioObjectPropertyAddress, value: f32) -> bool {
        if !is_settable(object_id, address) {
            return false;
        }
        let clamped = value.clamp(0.0, 1.0);
        // SAFETY: `clamped` lives across the call and `size` matches its exact byte size.
        unsafe {
            AudioObjectSetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                size_of::<f32>() as u32,
                (&clamped as *const f32).cast::<c_void>(),
            ) == 0
        }
    }

    fn get_service_f32(
        object_id: AudioObjectID,
        address: &AudioObjectPropertyAddress,
    ) -> Option<f32> {
        // SAFETY: `value` is initialized and `size` matches its exact byte size.
        unsafe {
            if AudioHardwareServiceHasProperty(object_id, address) == 0 {
                return None;
            }
            let mut value: f32 = 0.0;
            let mut size = size_of::<f32>() as u32;
            let status = AudioHardwareServiceGetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                &mut size,
                (&mut value as *mut f32).cast::<c_void>(),
            );
            (status == 0 && value.is_finite()).then_some(value)
        }
    }

    fn set_service_f32(
        object_id: AudioObjectID,
        address: &AudioObjectPropertyAddress,
        value: f32,
    ) -> bool {
        // SAFETY: `address` points to a valid stack struct and `settable` / `clamped` live across the calls.
        unsafe {
            if AudioHardwareServiceHasProperty(object_id, address) == 0 {
                return false;
            }
            let mut settable: u8 = 0;
            if AudioHardwareServiceIsPropertySettable(object_id, address, &mut settable) != 0
                || settable == 0
            {
                return false;
            }
            let clamped = value.clamp(0.0, 1.0);
            AudioHardwareServiceSetPropertyData(
                object_id,
                address,
                0,
                std::ptr::null(),
                size_of::<f32>() as u32,
                (&clamped as *const f32).cast::<c_void>(),
            ) == 0
        }
    }

    pub(super) struct PlatformBackend;

    impl OutputAudioBackend for PlatformBackend {
        fn default_output_device(&self) -> Option<u32> {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            get_u32(K_AUDIO_OBJECT_SYSTEM_OBJECT, &address).filter(|&id| id != 0)
        }

        fn get_mute(&self, device_id: u32, element: u32) -> Option<bool> {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_DEVICE_PROPERTY_MUTE,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: element,
            };
            get_u32(device_id, &address).map(|v| v != 0)
        }

        fn set_mute(&self, device_id: u32, element: u32, muted: bool) -> bool {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_DEVICE_PROPERTY_MUTE,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: element,
            };
            set_u32(device_id, &address, u32::from(muted))
        }

        fn get_virtual_main_volume(&self, device_id: u32) -> Option<f32> {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_HARDWARE_SERVICE_PROPERTY_VIRTUAL_MAIN_VOLUME,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            get_service_f32(device_id, &address)
        }

        fn set_virtual_main_volume(&self, device_id: u32, volume: f32) -> bool {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_HARDWARE_SERVICE_PROPERTY_VIRTUAL_MAIN_VOLUME,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            set_service_f32(device_id, &address, volume)
        }

        fn get_channel_volume(&self, device_id: u32, element: u32) -> Option<f32> {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_DEVICE_PROPERTY_VOLUME_SCALAR,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: element,
            };
            get_f32(device_id, &address)
        }

        fn set_channel_volume(&self, device_id: u32, element: u32, volume: f32) -> bool {
            let address = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_DEVICE_PROPERTY_VOLUME_SCALAR,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                m_element: element,
            };
            set_f32(device_id, &address, volume)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::OutputAudioBackend;

    pub(super) struct PlatformBackend;

    impl OutputAudioBackend for PlatformBackend {
        fn default_output_device(&self) -> Option<u32> {
            None
        }
        fn get_mute(&self, _device_id: u32, _element: u32) -> Option<bool> {
            None
        }
        fn set_mute(&self, _device_id: u32, _element: u32, _muted: bool) -> bool {
            false
        }
        fn get_virtual_main_volume(&self, _device_id: u32) -> Option<f32> {
            None
        }
        fn set_virtual_main_volume(&self, _device_id: u32, _volume: f32) -> bool {
            false
        }
        fn get_channel_volume(&self, _device_id: u32, _element: u32) -> Option<f32> {
            None
        }
        fn set_channel_volume(&self, _device_id: u32, _element: u32, _volume: f32) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct FakeAudioState {
        device_id: Option<u32>,
        mutes: HashMap<u32, bool>,
        mute_settable: bool,
        virtual_volume: Option<f32>,
        channel_volumes: HashMap<u32, f32>,
    }

    struct FakeBackend(Mutex<FakeAudioState>);

    impl FakeBackend {
        fn speaker(muted: bool, volume: f32) -> Self {
            let mut mutes = HashMap::new();
            mutes.insert(0, muted);
            Self(Mutex::new(FakeAudioState {
                device_id: Some(42),
                mutes,
                mute_settable: true,
                virtual_volume: Some(volume),
                channel_volumes: HashMap::new(),
            }))
        }

        fn volume_only(volume: f32) -> Self {
            Self(Mutex::new(FakeAudioState {
                device_id: Some(99),
                mutes: HashMap::new(),
                mute_settable: false,
                virtual_volume: Some(volume),
                channel_volumes: HashMap::new(),
            }))
        }
    }

    impl OutputAudioBackend for FakeBackend {
        fn default_output_device(&self) -> Option<u32> {
            self.0.lock().unwrap().device_id
        }
        fn get_mute(&self, _device_id: u32, element: u32) -> Option<bool> {
            self.0.lock().unwrap().mutes.get(&element).copied()
        }
        fn set_mute(&self, _device_id: u32, element: u32, muted: bool) -> bool {
            let mut s = self.0.lock().unwrap();
            if !s.mute_settable || !s.mutes.contains_key(&element) {
                return false;
            }
            s.mutes.insert(element, muted);
            true
        }
        fn get_virtual_main_volume(&self, _device_id: u32) -> Option<f32> {
            self.0.lock().unwrap().virtual_volume
        }
        fn set_virtual_main_volume(&self, _device_id: u32, volume: f32) -> bool {
            let mut s = self.0.lock().unwrap();
            if s.virtual_volume.is_none() {
                return false;
            }
            s.virtual_volume = Some(volume);
            true
        }
        fn get_channel_volume(&self, _device_id: u32, element: u32) -> Option<f32> {
            self.0
                .lock()
                .unwrap()
                .channel_volumes
                .get(&element)
                .copied()
        }
        fn set_channel_volume(&self, _device_id: u32, element: u32, volume: f32) -> bool {
            let mut s = self.0.lock().unwrap();
            if !s.channel_volumes.contains_key(&element) {
                return false;
            }
            s.channel_volumes.insert(element, volume);
            true
        }
    }

    #[test]
    fn behavior_ids_round_trip_and_reject_unknown_values() {
        assert_eq!(
            RecordingAudioBehavior::from_id("off"),
            Some(RecordingAudioBehavior::Off)
        );
        assert_eq!(
            RecordingAudioBehavior::from_id("duck"),
            Some(RecordingAudioBehavior::Duck)
        );
        assert_eq!(
            RecordingAudioBehavior::from_id("mute"),
            Some(RecordingAudioBehavior::Mute)
        );
        assert_eq!(RecordingAudioBehavior::from_id("loud"), None);
    }

    #[test]
    fn mute_mutes_and_restores_without_touching_already_muted_device() {
        let ctrl = OutputController::new();
        ctrl.set_behavior(RecordingAudioBehavior::Mute);

        let backend = FakeBackend::speaker(false, 0.7);
        let token = ctrl.begin_session(&backend);
        ctrl.engage_for_session(token, &backend);
        assert_eq!(backend.get_mute(42, 0), Some(true));

        ctrl.end_session(&backend);
        assert_eq!(backend.get_mute(42, 0), Some(false));

        // Already muted before recording: must stay muted afterward.
        let already_muted = FakeBackend::speaker(true, 0.7);
        let token2 = ctrl.begin_session(&already_muted);
        ctrl.engage_for_session(token2, &already_muted);
        assert_eq!(already_muted.get_mute(42, 0), Some(true));
        ctrl.end_session(&already_muted);
        assert_eq!(already_muted.get_mute(42, 0), Some(true));
    }

    #[test]
    fn mute_falls_back_to_volume_zero_on_devices_without_hardware_mute() {
        let ctrl = OutputController::new();
        ctrl.set_behavior(RecordingAudioBehavior::Mute);

        let backend = FakeBackend::volume_only(0.65);
        let token = ctrl.begin_session(&backend);
        ctrl.engage_for_session(token, &backend);
        assert_eq!(backend.get_virtual_main_volume(99), Some(0.0));

        ctrl.end_session(&backend);
        assert_eq!(backend.get_virtual_main_volume(99), Some(0.65));
    }

    #[test]
    fn duck_lowers_volume_restores_original_and_respects_manual_override() {
        let ctrl = OutputController::new();
        ctrl.set_behavior(RecordingAudioBehavior::Duck);

        let backend = FakeBackend::speaker(false, 0.8);
        let token = ctrl.begin_session(&backend);
        ctrl.engage_for_session(token, &backend);
        assert!((backend.get_virtual_main_volume(42).unwrap() - 0.15).abs() < 0.001);

        ctrl.end_session(&backend);
        assert!((backend.get_virtual_main_volume(42).unwrap() - 0.8).abs() < 0.001);

        // User manually raises volume during recording: restore must not clobber it.
        let token2 = ctrl.begin_session(&backend);
        ctrl.engage_for_session(token2, &backend);
        backend.set_virtual_main_volume(42, 0.5);
        ctrl.end_session(&backend);
        assert!((backend.get_virtual_main_volume(42).unwrap() - 0.5).abs() < 0.001);

        // Very quiet volume is not raised by ducking.
        let quiet = FakeBackend::speaker(false, 0.02);
        let token3 = ctrl.begin_session(&quiet);
        ctrl.engage_for_session(token3, &quiet);
        assert!((quiet.get_virtual_main_volume(42).unwrap() - 0.02).abs() < 0.001);
        ctrl.end_session(&quiet);
    }

    #[test]
    fn stale_session_token_never_engages_after_recording_already_ended() {
        let ctrl = OutputController::new();
        ctrl.set_behavior(RecordingAudioBehavior::Mute);
        let backend = FakeBackend::speaker(false, 0.6);

        let token = ctrl.begin_session(&backend);
        ctrl.end_session(&backend);
        // Delayed start-cue callback fires after stop/abort: must be ignored!
        ctrl.engage_for_session(token, &backend);
        assert_eq!(backend.get_mute(42, 0), Some(false));
    }
}
