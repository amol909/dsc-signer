use std::path::PathBuf;

/// Known locations of PKCS#11 drivers for tokens that Indian CAs supply.
///
/// Order matters: if two drivers see the same token, the first one is used. The
/// CryptoID `_f2` and `_f3` drivers come before the wrapper that loads them.
#[cfg(target_os = "macos")]
const KNOWN_DRIVERS: &[&str] = &[
    "/usr/local/lib/libcastle_v2.1.0.0.dylib",
    "/usr/local/lib/libcryptoida_pkcs11_f2.dylib",
    "/usr/local/lib/libcryptoida_pkcs11_f3.dylib",
    "/usr/local/lib/libcryptoida_pkcs11.dylib",
    // These paths come from eMudhra emBridge 3.2.8. They are not tested with a token.
    "/usr/local/lib/libcastle.1.0.0.dylib",
    "/usr/local/lib/wdProxKeyUsbKeyTool/libwdpkcs_Proxkey.dylib",
    "/usr/local/lib/wdTrustkeyUsbKeyTool/TRUSTKEYP11_ND_v34.dylib",
    "/usr/local/lib/libeTPkcs11.dylib",
    "/opt/Precision_Biometric/InnaITDSC/libraries/libInnaITPKCS11Driver.dylib",
    "/usr/local/lib/libbit4ipki.dylib",
    "/usr/local/lib/libykcs11.dylib",
];

#[cfg(not(target_os = "macos"))]
const KNOWN_DRIVERS: &[&str] = &[];

pub fn installed() -> Vec<PathBuf> {
    KNOWN_DRIVERS
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .collect()
}
