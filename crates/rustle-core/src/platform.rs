#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Platform {
    #[default]
    MacOs,
    Windows,
}

impl Platform {
    pub const ALL: [Platform; 2] = [Platform::MacOs, Platform::Windows];
}
