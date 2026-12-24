#![allow(unsafe_code)]

use std::fmt::Write;
use std::ptr;

use crate::edition::THROWAWAY_CERTIFICATE;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_SHA1_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptHash,
    CRYPT_VERIFY_MESSAGE_PARA, CertFreeCertificateContext, CryptVerifyDetachedMessageSignature,
    PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};

pub const SIGNING_CERTIFICATE: &[u8] = include_bytes!("../../../packaging/signing-certificate.der");
pub const UPDATE_CERTIFICATE: &[u8] = if THROWAWAY_CERTIFICATE.is_empty() {
    SIGNING_CERTIFICATE
} else {
    &decoded::<{ THROWAWAY_CERTIFICATE.len() / 2 }>(THROWAWAY_CERTIFICATE)
};
pub const SIGNATURE_SUFFIX: &str = ".p7s";

/// Reads bytes written as hexadecimal while compiling.
///
/// # Arguments
/// * `text` - Two lowercase digits per byte.
///
/// # Returns
/// The bytes.
///
/// # Panics
/// Stops the compilation for any other text.
const fn decoded<const N: usize>(text: &str) -> [u8; N] {
    let text = text.as_bytes();
    assert!(text.len() == 2 * N);
    let mut bytes = [0; N];
    let mut at = 0;
    while at < text.len() {
        let digit = match text[at] {
            digit @ b'0'..=b'9' => digit - b'0',
            letter @ b'a'..=b'f' => letter - b'a' + 10,
            _ => panic!("a certificate is written in lowercase hexadecimal"),
        };
        bytes[at / 2] = bytes[at / 2] << 4 | digit;
        at += 1;
    }
    bytes
}

/// Tells whether a detached CMS signature covers some bytes and was made with one certificate's key.
///
/// # Arguments
/// * `content` - What was signed.
/// * `signature` - The signature, in DER.
/// * `certificate` - The only certificate trusted, in DER.
///
/// # Returns
/// False for any other bytes, key or certificate.
pub fn signed_by(content: &[u8], signature: &[u8], certificate: &[u8]) -> bool {
    let (Ok(content_size), Ok(signature_size), Ok(parameters_size)) = (
        u32::try_from(content.len()),
        u32::try_from(signature.len()),
        u32::try_from(size_of::<CRYPT_VERIFY_MESSAGE_PARA>()),
    ) else {
        return false;
    };
    let parameters = CRYPT_VERIFY_MESSAGE_PARA {
        cbSize: parameters_size,
        dwMsgAndCertEncodingType: X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
        ..Default::default()
    };
    let mut signer = ptr::null_mut();
    let verified = unsafe {
        CryptVerifyDetachedMessageSignature(
            &parameters,
            0,
            signature.as_ptr(),
            signature_size,
            1,
            &content.as_ptr(),
            &content_size,
            &mut signer,
        )
    } != 0;
    if signer.is_null() {
        return false;
    }
    let found = unsafe {
        std::slice::from_raw_parts((*signer).pbCertEncoded, (*signer).cbCertEncoded as usize)
    };
    let trusted = found == certificate;
    unsafe { CertFreeCertificateContext(signer) };
    verified && trusted
}

/// Computes the SHA-1 of some bytes, which only names a certificate and proves nothing.
///
/// # Arguments
/// * `bytes` - The bytes.
///
/// # Returns
/// Lowercase hexadecimal, or `None` when Windows cannot compute it.
pub fn sha1(bytes: &[u8]) -> Option<String> {
    digest::<20>(BCRYPT_SHA1_ALG_HANDLE, bytes)
}

/// Computes the SHA-256 of some bytes.
///
/// # Arguments
/// * `bytes` - The bytes.
///
/// # Returns
/// Lowercase hexadecimal, or `None` when Windows cannot compute it.
pub fn sha256(bytes: &[u8]) -> Option<String> {
    digest::<32>(BCRYPT_SHA256_ALG_HANDLE, bytes)
}

/// Computes a digest of `N` bytes.
///
/// # Arguments
/// * `algorithm` - The algorithm, whose digests have that size.
/// * `bytes` - What to digest.
///
/// # Returns
/// Lowercase hexadecimal, or `None` when Windows cannot compute it.
fn digest<const N: usize>(algorithm: BCRYPT_ALG_HANDLE, bytes: &[u8]) -> Option<String> {
    let mut digest = [0u8; N];
    let status = unsafe {
        BCryptHash(
            algorithm,
            ptr::null(),
            0,
            bytes.as_ptr(),
            u32::try_from(bytes.len()).ok()?,
            digest.as_mut_ptr(),
            u32::try_from(N).ok()?,
        )
    };
    (status >= 0).then(|| {
        digest.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERTIFICATE: &[u8] = include_bytes!("../tests/signature/certificate.der");
    const FILE: &[u8] = include_bytes!("../tests/signature/file.txt");
    const TRUSTED: &[u8] = include_bytes!("../tests/signature/trusted.p7s");

    #[test]
    fn a_signature_made_by_openssl_with_the_trusted_certificate_is_accepted() {
        assert!(signed_by(FILE, TRUSTED, CERTIFICATE));
    }

    #[test]
    fn one_changed_byte_is_refused_wherever_it_is() {
        for at in [0, FILE.len() / 2, FILE.len() - 1] {
            let mut changed = FILE.to_vec();
            changed[at] ^= 1;
            assert!(!signed_by(&changed, TRUSTED, CERTIFICATE), "byte {at}");
        }
        assert!(!signed_by(&FILE[1..], TRUSTED, CERTIFICATE));
        assert!(!signed_by(b"", TRUSTED, CERTIFICATE));
    }

    #[test]
    fn another_certificate_is_refused_even_with_the_same_name_and_number() {
        for signature in [
            include_bytes!("../tests/signature/other.p7s").as_slice(),
            include_bytes!("../tests/signature/forged.p7s"),
        ] {
            assert!(!signed_by(FILE, signature, CERTIFICATE));
        }
        assert!(!signed_by(FILE, TRUSTED, SIGNING_CERTIFICATE));
    }

    #[test]
    fn a_signature_of_another_file_is_refused() {
        let signature = include_bytes!("../tests/signature/another-file.p7s");
        assert!(!signed_by(FILE, signature, CERTIFICATE));
        assert!(signed_by(
            b"Rustle 0.6.1 for Windows\n",
            signature,
            CERTIFICATE
        ));
    }

    #[test]
    fn a_damaged_or_missing_signature_is_refused() {
        for size in [0, 1, TRUSTED.len() / 2, TRUSTED.len() - 1] {
            assert!(!signed_by(FILE, &TRUSTED[..size], CERTIFICATE), "{size}");
        }
        let mut changed = TRUSTED.to_vec();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(!signed_by(FILE, &changed, CERTIFICATE));
        assert!(!signed_by(FILE, FILE, CERTIFICATE));
    }

    #[test]
    fn a_certificate_can_be_given_in_hexadecimal() {
        assert_eq!(decoded("00ff10a9"), [0x00, 0xff, 0x10, 0xa9]);
        assert_eq!(decoded::<0>(""), [0u8; 0]);
        for wrong in ["0", "0g", "0F", "0011"] {
            assert!(std::panic::catch_unwind(|| decoded::<1>(wrong)).is_err());
        }
        assert_eq!(UPDATE_CERTIFICATE, SIGNING_CERTIFICATE);
    }

    #[test]
    fn digests_match_the_published_test_values() {
        assert_eq!(
            sha1(b"abc").unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
