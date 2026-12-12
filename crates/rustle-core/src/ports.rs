use crate::secret::{Secret, SecretError, SecretId, Service};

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
