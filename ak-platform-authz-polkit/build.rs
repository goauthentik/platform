fn main() {
    glib_build_tools::compile_resources(
        &["data", "../ak-agent-desktop/src-tauri/icons"],
        "data/resources.gresource.xml",
        "resources.gresource",
    );
}
