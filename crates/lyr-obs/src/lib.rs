//! OBS Studio source plugin.
//!
//! Builds as `lyric_obs.dll`. Drop it into `obs-plugins/64bit` (or a portable
//! install) and add a "Lyric Overlay" source to a scene.
//!
//! The plugin links against an import library generated from the installed OBS
//! (`scripts/make-obs-lib.ps1`). Without that library the crate compiles to an
//! empty DLL so the rest of the workspace still builds.

#![allow(unsafe_code)]

#[cfg(has_obs)]
mod color;

#[cfg(has_obs)]
mod locale;

#[cfg(has_obs)]
mod obs;

#[cfg(has_obs)]
mod plugin;

#[cfg(has_obs)]
mod spectrum;
mod style;

/// Present so the crate is never empty.
#[cfg(not(has_obs))]
#[no_mangle]
pub extern "C" fn lyric_obs_built_without_obs_sdk() -> u32 {
    0
}
