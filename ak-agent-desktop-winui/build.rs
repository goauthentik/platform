fn main() {
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    #[cfg(feature = "self-contained")]
    windows_reactor_setup::as_self_contained();
    windows_exe_info::icon::icon_ico("../vpkg/windows/resources/icon.ico");
    if let Err(e) = windows_exe_info::versioninfo::VersionInfo::from_cargo_env_ex(
        Some("authentik Agent"),
        Some("Authentik Security Inc."),
        Some("2026 Authentik Security Inc."),
        None,
    )
    .link()
    {
        println!("cargo::error={e}");
    }
}
