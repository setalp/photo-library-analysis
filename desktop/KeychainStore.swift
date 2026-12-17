import Foundation
import Security

/// Where the Gemini key lives. It goes only into a request header to Google, never to the
/// engine, a log or a file.
protocol KeyStore: Sendable {
    /// nil when no key is saved. Throws `KeyStoreProblem.unreadable` when macOS will not
    /// hand back a saved key, as can happen after an app update; the app then asks again.
    func load() throws -> String?
    func save(_ key: String) throws
    func delete() throws
}

enum KeyStoreProblem: Error, Equatable, LocalizedError {
    case unreadable
    case notSaved(OSStatus)
    case notLikeAKey

    var errorDescription: String? {
        switch self {
        case .unreadable:
            "macOS would not hand back the saved Gemini key. Paste it again to save it anew."
        case .notSaved(let status): "The key could not be saved in the Keychain (\(status))."
        case .notLikeAKey: "That does not look like a Gemini key. Nothing was saved."
        }
    }

    /// Keys are letters, digits and a few marks; anything else is a pasting mistake.
    static func check(_ key: String) throws -> String {
        let key = key.trimmingCharacters(in: .whitespacesAndNewlines)
        let allowed = CharacterSet.alphanumerics.union(.init(charactersIn: "._-"))
        guard (20...400).contains(key.count), key.unicodeScalars.allSatisfy(allowed.contains),
            key.allSatisfy(\.isASCII)
        else { throw KeyStoreProblem.notLikeAKey }
        return key
    }
}

/// The login Keychain, as a generic password. After an app update macOS may refuse to
/// hand back an item an older build saved; a new key then goes into a new item, and the
/// app remembers which item is current.
struct KeychainStore: KeyStore {
    var service = "Library Atlas"
    /// Where the current item's name is remembered; tests use their own suite.
    var suite: String?
    private var defaults: UserDefaults { suite.flatMap(UserDefaults.init(suiteName:)) ?? .standard }
    private var accountKey: String { "\(service) Gemini key item" }
    private var account: String { defaults.string(forKey: accountKey) ?? "gemini" }

    private func query(_ account: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }

    func load() throws -> String? {
        var query = query(account)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        switch status {
        case errSecSuccess:
            guard let data = found as? Data, let key = String(data: data, encoding: .utf8)
            else { throw KeyStoreProblem.unreadable }
            return key
        case errSecItemNotFound: return nil
        default: throw KeyStoreProblem.unreadable
        }
    }

    func save(_ key: String) throws {
        let key = try KeyStoreProblem.check(key)
        let data = Data(key.utf8)
        var current = account
        SecItemDelete(query(current) as CFDictionary)
        var item = query(current)
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        var status = SecItemAdd(item as CFDictionary, nil)
        if status == errSecDuplicateItem {
            // An item this build may not replace: save a new one and use it from now on.
            current = "gemini-\(Int(Date().timeIntervalSince1970))"
            item[kSecAttrAccount as String] = current
            status = SecItemAdd(item as CFDictionary, nil)
        }
        guard status == errSecSuccess else { throw KeyStoreProblem.notSaved(status) }
        defaults.set(current, forKey: accountKey)
    }

    func delete() throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeyStoreProblem.notSaved(status)
        }
        defaults.removeObject(forKey: accountKey)
    }
}
