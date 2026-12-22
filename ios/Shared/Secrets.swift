import CryptoKit
import Foundation
import Security

/// The two keys this phone made: `link` is who it is to the PC, `push` scrambles what goes through Apple.
/// They never leave the phone's backup-free storage and can be read once it has been unlocked after a restart.
nonisolated enum Secrets {
    static func read(_ name: String) -> Data? {
        #if targetEnvironment(simulator)
        // An unsigned simulator build has no keychain group.
        return UserDefaults.standard.data(forKey: "secret." + name)
        #else
        var query = base(name)
        query[kSecReturnData as String] = true
        var out: CFTypeRef?
        return SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess ? out as? Data : nil
        #endif
    }

    /// The key is worth nothing if it is not kept, so a failure is the caller's to show.
    static func write(_ name: String, _ data: Data) throws {
        #if targetEnvironment(simulator)
        UserDefaults.standard.set(data, forKey: "secret." + name)
        #else
        SecItemDelete(base(name) as CFDictionary)
        var item = base(name)
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw NSError(domain: NSOSStatusErrorDomain, code: Int(status)) }
        #endif
    }

    static func remove(_ name: String) {
        #if targetEnvironment(simulator)
        UserDefaults.standard.removeObject(forKey: "secret." + name)
        #else
        SecItemDelete(base(name) as CFDictionary)
        #endif
    }

    /// Tells "there is none" from "the phone is still locked after a restart", when making a new one would
    /// throw the pairing away.
    static func isMissing(_ name: String) -> Bool {
        #if targetEnvironment(simulator)
        return read(name) == nil
        #else
        return SecItemCopyMatching(base(name) as CFDictionary, nil) == errSecItemNotFound
        #endif
    }

    private static func base(_ name: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "feresa",
            kSecAttrAccount as String: name,
        ]
    }

    // The card's extension gets errSecNotAvailable (-25291) from the keychain, so its copy of the key is a file in
    // the app group: readable only by these apps, locked until the first unlock after a restart, not backed up.
    private static var cardKeyFile: URL? {
        (Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String)
            .flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }?
            .appendingPathComponent("card-key")
    }

    static func shareWithCard() {
        guard let key = read("push"), var file = cardKeyFile, (try? Data(contentsOf: file)) != key else { return }
        try? key.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? file.setResourceValues(values)
    }

    static func stopSharingWithCard() {
        if let file = cardKeyFile { try? FileManager.default.removeItem(at: file) }
    }

    private static var pushKey: SymmetricKey? {
        (read("push") ?? cardKeyFile.flatMap { try? Data(contentsOf: $0) }).map { SymmetricKey(data: $0) }
    }

    static func seal(_ value: some Encodable) -> String? {
        guard let key = pushKey, let plain = try? JSONEncoder().encode(value),
              let box = try? ChaChaPoly.seal(plain, using: key) else { return nil }
        return box.combined.base64EncodedString()
    }

    static func unseal<T: Decodable>(_ sealed: String, as type: T.Type) -> T? {
        guard let key = pushKey, let data = Data(base64Encoded: sealed),
              let box = try? ChaChaPoly.SealedBox(combined: data),
              let plain = try? ChaChaPoly.open(box, using: key) else { return nil }
        return try? JSONDecoder().decode(T.self, from: plain)
    }
}
