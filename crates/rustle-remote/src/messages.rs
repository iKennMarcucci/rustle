use rustle_core::i18n::Language;

use crate::config::{MAX_DEPTH, MAX_FILE_BYTES, MAX_FILES, MAX_HOSTS, ReadProblemKind};
use crate::model::{
    MAX_ADDRESS_BYTES, MAX_HOPS, MAX_IDENTITY_BYTES, MAX_NAME_CHARS, MAX_USER_BYTES, Problem,
};

/// Picks the English or the Spanish text.
///
/// # Arguments
/// * `language` - The display language.
/// * `en` - The English text.
/// * `es` - The Spanish text.
///
/// # Returns
/// The text in that language.
fn pick(language: Language, en: String, es: String) -> String {
    match language {
        Language::En => en,
        Language::Es => es,
    }
}

impl Problem {
    /// Explains the problem to the user.
    ///
    /// # Arguments
    /// * `language` - The display language.
    ///
    /// # Returns
    /// One short sentence.
    pub fn message(&self, language: Language) -> String {
        let (en, es): (String, String) = match self {
            Problem::NameEmpty => (
                "Give the host a name".into(),
                "Ponle un nombre al host".into(),
            ),
            Problem::NameTooLong => (
                format!("Use at most {MAX_NAME_CHARS} characters"),
                format!("Usa como máximo {MAX_NAME_CHARS} caracteres"),
            ),
            Problem::NameMultiline | Problem::IdentityMultiline => {
                ("Use a single line".into(), "Usa una sola línea".into())
            }
            Problem::AddressEmpty => (
                "Type a host name, an IP address or a ~/.ssh/config alias".into(),
                "Escribe un nombre de host, una dirección IP o un alias de ~/.ssh/config".into(),
            ),
            Problem::AddressTooLong => (
                format!("Use at most {MAX_ADDRESS_BYTES} characters"),
                format!("Usa como máximo {MAX_ADDRESS_BYTES} caracteres"),
            ),
            Problem::AddressInvalid => (
                "Use letters, digits, dots, hyphens, underscores and colons only".into(),
                "Usa solo letras, dígitos, puntos, guiones, guiones bajos y dos puntos".into(),
            ),
            Problem::AddressDash | Problem::UserDash => (
                "It cannot start with a hyphen".into(),
                "No puede empezar con un guion".into(),
            ),
            Problem::UserTooLong => (
                format!("Use at most {MAX_USER_BYTES} characters"),
                format!("Usa como máximo {MAX_USER_BYTES} caracteres"),
            ),
            Problem::UserInvalid => (
                "Spaces, quotes and @ : / \\ ` $ % { } are not allowed".into(),
                "No se permiten espacios, comillas ni @ : / \\ ` $ % { }".into(),
            ),
            Problem::PortInvalid => (
                "Use a port from 1 to 65535, or leave it empty".into(),
                "Usa un puerto de 1 a 65535, o déjalo vacío".into(),
            ),
            Problem::IdentityEmpty => (
                "Choose the key file".into(),
                "Elige el archivo de la llave".into(),
            ),
            Problem::IdentityTooLong => (
                format!("Use at most {MAX_IDENTITY_BYTES} bytes"),
                format!("Usa como máximo {MAX_IDENTITY_BYTES} bytes"),
            ),
            Problem::IdentityRelative => (
                "Use a full path, or one that starts with ~/".into(),
                "Usa una ruta completa, o una que empiece con ~/".into(),
            ),
            Problem::IdentityVariable => (
                "Paths with ${ are not supported".into(),
                "No se admiten rutas con ${".into(),
            ),
            Problem::JumpUnknown => (
                "That jump host no longer exists".into(),
                "Ese host de salto ya no existe".into(),
            ),
            Problem::JumpSelf => (
                "A host cannot jump through itself".into(),
                "Un host no puede saltar a través de sí mismo".into(),
            ),
            Problem::JumpCycle => (
                "These jump hosts lead back to this host".into(),
                "Estos hosts de salto vuelven a este host".into(),
            ),
            Problem::JumpTooDeep => (
                format!("Use at most {MAX_HOPS} jump hosts in a row"),
                format!("Usa como máximo {MAX_HOPS} hosts de salto seguidos"),
            ),
        };
        pick(language, en, es)
    }
}

impl ReadProblemKind {
    /// Explains why part of the ssh config was not listed.
    ///
    /// # Arguments
    /// * `language` - The display language.
    ///
    /// # Returns
    /// One short sentence.
    pub fn message(&self, language: Language) -> String {
        let (en, es) = match self {
            ReadProblemKind::Unreadable(reason) => (
                format!("Could not be read: {reason}"),
                format!("No se pudo leer: {reason}"),
            ),
            ReadProblemKind::TooLarge => (
                format!(
                    "Larger than {} MB, not read",
                    MAX_FILE_BYTES / (1024 * 1024)
                ),
                format!(
                    "Pesa más de {} MB, no se leyó",
                    MAX_FILE_BYTES / (1024 * 1024)
                ),
            ),
            ReadProblemKind::TooManyFiles => (
                format!("More than {MAX_FILES} files included, the rest are not listed"),
                format!("Incluye más de {MAX_FILES} archivos, el resto no se muestra"),
            ),
            ReadProblemKind::TooManyHosts => (
                format!("More than {MAX_HOSTS} hosts, the rest are not listed"),
                format!("Más de {MAX_HOSTS} hosts, el resto no se muestra"),
            ),
            ReadProblemKind::TooDeep => (
                format!("Includes nested more than {MAX_DEPTH} levels are not followed"),
                format!("No se siguen Include anidados más de {MAX_DEPTH} niveles"),
            ),
            ReadProblemKind::Exposed(accounts) => (
                format!("ssh refuses it because others can change it: {accounts}"),
                format!("ssh lo rechaza porque otros pueden cambiarlo: {accounts}"),
            ),
        };
        pick(language, en, es)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_has_a_message_in_both_languages() {
        let problems = [
            Problem::NameEmpty,
            Problem::NameTooLong,
            Problem::NameMultiline,
            Problem::AddressEmpty,
            Problem::AddressTooLong,
            Problem::AddressInvalid,
            Problem::AddressDash,
            Problem::UserTooLong,
            Problem::UserInvalid,
            Problem::UserDash,
            Problem::PortInvalid,
            Problem::IdentityEmpty,
            Problem::IdentityTooLong,
            Problem::IdentityMultiline,
            Problem::IdentityRelative,
            Problem::IdentityVariable,
            Problem::JumpUnknown,
            Problem::JumpSelf,
            Problem::JumpCycle,
            Problem::JumpTooDeep,
        ];
        for problem in problems {
            let en = problem.message(Language::En);
            let es = problem.message(Language::Es);
            assert!(!en.is_empty() && !es.is_empty(), "{problem:?}");
            assert_ne!(en, es, "{problem:?}");
        }
        for kind in [
            ReadProblemKind::Unreadable("x".into()),
            ReadProblemKind::TooLarge,
            ReadProblemKind::TooManyFiles,
            ReadProblemKind::TooManyHosts,
            ReadProblemKind::TooDeep,
            ReadProblemKind::Exposed("x".into()),
        ] {
            assert_ne!(
                kind.message(Language::En),
                kind.message(Language::Es),
                "{kind:?}"
            );
        }
    }
}
