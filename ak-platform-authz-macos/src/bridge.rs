#![expect(
    unsafe_code,
    reason = "swift_bridge generates the unsafe FFI glue for these declarations"
)]

#[swift_bridge::bridge]
pub(crate) mod ffi {
    #[swift_bridge(swift_repr = "struct")]
    struct AccessRequestFfi {
        title: String,
        message: String,
        requesting_app: String,
        app_bundle_path: String,
        badge_icon_path: String,
        authentik_host: String,
        username: String,
        profile_name: String,
        reason: String,
        command: String,
        caller_json: String,
        details_json: String,
        note: String,
    }

    extern "Swift" {
        fn authenticate_with_touchid(req: AccessRequestFfi) -> bool;
        fn is_touchid_available() -> bool;
    }
}
