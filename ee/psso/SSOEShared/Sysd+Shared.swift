extension Sysd {
    /// This process's in-process sysd (ak-sysd-core); the app and its SSO extension each have
    /// one and share the enrollment through the keychain app group. Only fails if Rust can't
    /// start its runtime.
    static let shared = try? Sysd()
}
