import CTwoLibrary
import Foundation
import Security

/// Thin wrapper over the Rust C ABI (`twolibrary.h`). Calls block, so they are
/// always made off the main thread.
enum Bridge {
    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static var abiVersion: UInt32 { tl_abi_version() }

    /// Send `{"cmd": cmd, "args": args, "keys": ...}` and return `result`.
    static func call(_ cmd: String, _ args: [String: Any] = [:]) throws -> Any {
        var req: [String: Any] = ["cmd": cmd, "args": args]
        var keys: [String: String] = [:]
        if let k = Keychain.get("rekordbox") { keys["rekordbox"] = k }
        if let k = Keychain.get("onelibrary") { keys["onelibrary"] = k }
        req["keys"] = keys
        let data = try JSONSerialization.data(withJSONObject: req)
        let text = String(decoding: data, as: UTF8.self)
        guard let raw = text.withCString({ tl_call($0) }) else { throw Failure(message: "bridge returned nothing") }
        defer { tl_free(raw) }
        let out = Data(String(cString: raw).utf8)
        guard let obj = try JSONSerialization.jsonObject(with: out) as? [String: Any] else {
            throw Failure(message: "bridge returned malformed JSON")
        }
        if obj["ok"] as? Bool == true { return obj["result"] ?? NSNull() }
        throw Failure(message: obj["error"] as? String ?? "unknown error")
    }

    static func decode<T: Decodable>(_ type: T.Type, _ cmd: String, _ args: [String: Any] = [:]) throws -> T {
        let any = try call(cmd, args)
        let data = try JSONSerialization.data(withJSONObject: any, options: [.fragmentsAllowed])
        return try JSONDecoder().decode(T.self, from: data)
    }

    /// Run a bridge call on a background queue.
    static func run<T>(_ work: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global(qos: .userInitiated).async {
                do { cont.resume(returning: try work()) } catch { cont.resume(throwing: error) }
            }
        }
    }
}

/// SQLCipher passphrases live in the login keychain, never in files.
enum Keychain {
    private static let service = "io.github.twolibrary.keys"

    static func get(_ account: String) -> String? {
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &item) == errSecSuccess, let d = item as? Data else { return nil }
        return String(data: d, encoding: .utf8)
    }

    @discardableResult
    static func set(_ account: String, _ value: String) -> Bool {
        remove(account)
        let q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecValueData as String: Data(value.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        return SecItemAdd(q as CFDictionary, nil) == errSecSuccess
    }

    static func remove(_ account: String) {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
        SecItemDelete(q as CFDictionary)
    }
}
