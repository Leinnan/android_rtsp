//! What viewers may change about the camera. ONVIF has no call for "use the
//! other lens", so each control is offered as a PTZ preset: nearly every
//! viewer can list those and recall one.

/// One thing a viewer can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraControl {
    /// Stream from the camera on the back.
    RearCamera,
    /// Stream from the camera on the screen side.
    FrontCamera,
    /// Turn the flash on as a lamp.
    FlashOn,
    /// Turn the flash off.
    FlashOff,
}

impl CameraControl {
    /// The preset's token. Viewers may store it, so it must not change.
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::RearCamera => "rear",
            Self::FrontCamera => "front",
            Self::FlashOn => "flash-on",
            Self::FlashOff => "flash-off",
        }
    }

    /// The preset's name, shown to the user.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::RearCamera => "Rear camera",
            Self::FrontCamera => "Front camera",
            Self::FlashOn => "Flash on",
            Self::FlashOff => "Flash off",
        }
    }
}
