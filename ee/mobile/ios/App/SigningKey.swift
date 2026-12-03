import Foundation
import LocalAuthentication
import Security

/// Per-account P-256 key in the Secure Enclave; signing requires Face ID / Touch ID / passcode.
enum SigningKey {
    enum Failure: Error { case keychain(String) }

    // DER SubjectPublicKeyInfo header for an uncompressed P-256 point.
    private static let spkiHeader = Data([
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08,
        0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ])

    private static func tag(_ device: String) -> Data {
        Data("io.goauthentik.app.sign.\(device)".utf8)
    }

    /// Creates the key and returns its public key as base64 DER SPKI.
    static func create(device: String) throws -> String {
        var error: Unmanaged<CFError>?
        guard
            let access = SecAccessControlCreateWithFlags(
                nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                [.privateKeyUsage, .userPresence], &error
            )
        else { throw Failure.keychain("access control: \(String(describing: error))") }
        var attrs: [String: Any] = [
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeySizeInBits as String: 256,
            kSecPrivateKeyAttrs as String: [
                kSecAttrIsPermanent as String: true,
                kSecAttrApplicationTag as String: tag(device),
                kSecAttrAccessControl as String: access,
            ],
        ]
        #if !targetEnvironment(simulator)
            // ponytail: simulator has no Secure Enclave, keys there are software keys.
            attrs[kSecAttrTokenID as String] = kSecAttrTokenIDSecureEnclave
        #endif
        guard let key = SecKeyCreateRandomKey(attrs as CFDictionary, &error),
            let pub = SecKeyCopyPublicKey(key),
            let raw = SecKeyCopyExternalRepresentation(pub, &error) as Data?
        else { throw Failure.keychain("create: \(String(describing: error))") }
        return (spkiHeader + raw).base64EncodedString()
    }

    static func delete(device: String) {
        SecItemDelete(
            [
                kSecClass as String: kSecClassKey,
                kSecAttrApplicationTag as String: tag(device),
            ] as CFDictionary)
    }

    /// DER ECDSA-SHA256 signature over `data`. Always asks for Face ID / Touch ID / passcode first,
    /// showing `reason`; the key's own user-presence requirement then reuses that check.
    static func sign(_ data: Data, device: String, reason: String) async throws -> Data {
        let context = LAContext()
        try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        let query: [String: Any] = [
            kSecClass as String: kSecClassKey,
            kSecAttrApplicationTag as String: tag(device),
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecReturnRef as String: true,
            kSecUseAuthenticationContext as String: context,
        ]
        var ref: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &ref) == errSecSuccess, let ref,
            CFGetTypeID(ref) == SecKeyGetTypeID()
        else { throw Failure.keychain("signing key missing") }
        var error: Unmanaged<CFError>?
        guard
            let sig = SecKeyCreateSignature(
                ref as! SecKey, .ecdsaSignatureMessageX962SHA256, data as CFData, &error
            ) as Data?
        else { throw Failure.keychain("sign: \(String(describing: error))") }
        return sig
    }
}
