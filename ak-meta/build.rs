use std::env;

fn main() {
    let envs = vec!["AK_VERSION", "AK_BUILDHASH", "AK_TAG"];
    for key in envs {
        println!("cargo::rerun-if-env-changed={key}");
        let v = if let Ok(v) = env::var(key) {
            v
        } else {
            println!("cargo::warning=Failed to get value for {key}");
            String::new()
        };
        println!("cargo:rustc-env={key}={v}");
    }
}
