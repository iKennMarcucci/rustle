use crate::config::{Loaded, Stamp, StoreError, StoredTheme, WindowState};
use crate::keymap::Keymap;
use crate::secret::{Secret, SecretError, SecretId, Service};
use crate::settings::{SettingChange, Settings};
use crate::theme::ThemeBase;

pub trait UiSoundPlayer {
    /// Plays the synthesized click without blocking.
    fn play_click(&self);
}

pub trait SystemPreferences {
    /// Returns the user's ordered language preferences.
    ///
    /// # Returns
    /// BCP 47 tags, most preferred first.
    fn preferred_languages(&self) -> Vec<String>;

    /// Tells whether the system setting "Play user interface sound effects" is on.
    ///
    /// # Returns
    /// True when interface sounds are enabled.
    fn ui_sounds_enabled(&self) -> bool;

    /// Tells whether the accessibility setting "Reduce motion" is on.
    ///
    /// # Returns
    /// True when animations should be skipped.
    fn reduce_motion(&self) -> bool;

    /// Returns the user's region locale, such as `es_CO`.
    ///
    /// # Returns
    /// The locale identifier, or `None` when the system does not report one.
    fn locale_identifier(&self) -> Option<String>;
}

pub trait SecretStore {
    /// Reads a secret; the system may ask the user for access first.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// The value, or `None` when there is no such item.
    ///
    /// # Errors
    /// `Denied`, `Unavailable`, `Invalid` for a stored value that is not one line, else `Failed`.
    fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError>;

    /// Tells whether a secret exists, reading its attributes only, so the system never asks for access.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// True when it exists.
    ///
    /// # Errors
    /// `Unavailable`, else `Failed`.
    fn exists(&self, id: &SecretId) -> Result<bool, SecretError>;

    /// Writes a secret, replacing the one with the same id.
    ///
    /// # Arguments
    /// * `id` - The item.
    /// * `secret` - The value.
    /// * `label` - The name the system shows for the item.
    ///
    /// # Errors
    /// `Denied`, `Unavailable`, else `Failed`; nothing is changed then.
    fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError>;

    /// Deletes a secret.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// True when there was one.
    ///
    /// # Errors
    /// `Denied`, `Unavailable`, else `Failed`.
    fn delete(&self, id: &SecretId) -> Result<bool, SecretError>;

    /// Deletes every secret Rustle stored for a service.
    ///
    /// # Arguments
    /// * `service` - SSH hosts or job variables.
    ///
    /// # Returns
    /// How many were deleted.
    ///
    /// # Errors
    /// `Denied`, `Unavailable`, else `Failed`.
    fn delete_all(&self, service: Service) -> Result<usize, SecretError>;
}

pub trait SettingsRepo: Send + Sync {
    /// Reads the settings file; a missing file gives the defaults.
    ///
    /// # Returns
    /// The settings, with defaults for every unusable value, and what was wrong.
    fn load(&self) -> Loaded<Settings>;

    /// Writes one setting, keeping the rest of the file as it is.
    ///
    /// # Arguments
    /// * `change` - The new value.
    ///
    /// # Errors
    /// Returns `Broken` when the file does not parse, or the write error.
    fn write(&self, change: &SettingChange) -> Result<(), StoreError>;

    /// Identifies the file's current contents cheaply.
    ///
    /// # Returns
    /// A stamp that differs once the file has changed.
    fn stamp(&self) -> Stamp;
}

pub trait KeymapRepo: Send + Sync {
    /// Reads the keymap file; a missing file gives the defaults.
    ///
    /// # Returns
    /// The keymap and the entries that were skipped.
    fn load(&self) -> Loaded<Keymap>;

    /// Writes the keymap's overrides, keeping comments.
    ///
    /// # Arguments
    /// * `keymap` - The keymap.
    ///
    /// # Errors
    /// Returns `Broken` when the file does not parse, or the write error.
    fn write(&self, keymap: &Keymap) -> Result<(), StoreError>;

    /// Identifies the file's current contents cheaply.
    ///
    /// # Returns
    /// A stamp that differs once the file has changed.
    fn stamp(&self) -> Stamp;
}

pub trait ThemeRepo: Send + Sync {
    /// Reads every theme file.
    ///
    /// # Returns
    /// The usable themes and what was wrong with the others.
    fn load(&self) -> Loaded<Vec<StoredTheme>>;

    /// Writes a theme file.
    ///
    /// # Arguments
    /// * `slug` - The file stem of the theme being replaced, or `None` for a new one.
    /// * `theme` - The theme.
    ///
    /// # Returns
    /// The file stem written.
    ///
    /// # Errors
    /// Returns the write error.
    fn save(&self, slug: Option<&str>, theme: &ThemeBase) -> Result<String, StoreError>;

    /// Deletes a theme file.
    ///
    /// # Arguments
    /// * `slug` - The theme's file stem.
    ///
    /// # Errors
    /// Returns the removal error.
    fn delete(&self, slug: &str) -> Result<(), StoreError>;

    /// Identifies the folder's current contents cheaply.
    ///
    /// # Returns
    /// A stamp that differs once a theme file has changed.
    fn stamp(&self) -> Stamp;
}

pub trait WindowStateRepo: Send + Sync {
    /// Reads the saved window frame and sidebar width.
    ///
    /// # Returns
    /// The state, cleaned of unusable values; empty when nothing is saved.
    fn load(&self) -> WindowState;

    /// Saves the window frame and sidebar width.
    ///
    /// # Arguments
    /// * `state` - The state.
    ///
    /// # Errors
    /// Returns the write error.
    fn save(&self, state: &WindowState) -> Result<(), StoreError>;
}
