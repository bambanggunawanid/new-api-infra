/// How a page is looked at.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// Width in CSS pixels.
    pub width: u32,
    /// Height in CSS pixels.
    pub height: u32,
    /// Pixels of the screen for one CSS pixel.
    pub scale: f64,
    /// A phone: touch, the phone's way of laying out a page, and a phone's name in the user agent.
    pub phone: bool,
    /// Whether the system is set to dark.
    pub dark: bool,
    /// Whether pages may run scripts.
    pub scripts: bool,
    /// Whether the system asks for less motion.
    pub less_motion: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self::desktop()
    }
}

impl Look {
    /// 1360 by 860, light, with scripts.
    pub fn desktop() -> Self {
        Self::size(1_360, 860)
    }

    /// Any size. Pictures that people will look at closely are taken with `LOOK_SCALE=2`: twice as many pixels.
    pub fn size(width: u32, height: u32) -> Self {
        let scale = std::env::var("LOOK_SCALE").ok().and_then(|scale| scale.parse().ok()).unwrap_or(1.0);
        Self { width, height, scale, phone: false, dark: false, scripts: true, less_motion: false }
    }

    /// A phone, 390 by 844.
    pub fn phone() -> Self {
        Self { scale: 2.0, phone: true, ..Self::size(390, 844) }
    }

    /// Dark.
    #[must_use]
    pub fn dark(mut self) -> Self {
        self.dark = true;
        self
    }

    /// Without scripts.
    #[must_use]
    pub fn without_script(mut self) -> Self {
        self.scripts = false;
        self
    }

    /// With less motion.
    #[must_use]
    pub fn less_motion(mut self) -> Self {
        self.less_motion = true;
        self
    }
}
