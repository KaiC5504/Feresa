import FeresaLink
import Foundation

extension AppInfo {
    static var this: AppInfo {
        let bundle = Bundle.main
        return AppInfo(
            bundleId: bundle.bundleIdentifier ?? "", teamId: team, apple: isTestBuild ? .test : .live,
            version: bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")
    }

    /// The keychain names every item's group, which starts with the team the app was signed by.
    private static var team: String {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "feresa",
            kSecAttrAccount as String: "link", kSecReturnAttributes as String: true,
        ]
        var out: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &out) == errSecSuccess,
              let group = (out as? [String: Any])?[kSecAttrAccessGroup as String] as? String else { return "" }
        return String(group.prefix { $0 != "." })
    }

    /// Only a build put on the phone from a Mac carries a profile, and that one says which service it may use.
    private static var isTestBuild: Bool {
        guard let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
              let data = try? Data(contentsOf: url) else { return false }
        let text = String(decoding: data, as: UTF8.self)
        guard let at = text.range(of: "<key>aps-environment</key>") else { return false }
        return text[at.upperBound...].prefix(60).contains("development")
    }
}
