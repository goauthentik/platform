use std::{process, thread};

use ak_platform_authz_macos::{AccessRequest, authenticate_with_touchid};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_foundation::MainThreadMarker;

fn main() {
    // The prompt is shown on the main queue while the calling thread blocks, so (like
    // the real caller) ask from another thread and run the AppKit loop on main.
    thread::spawn(|| {
        let res = authenticate_with_touchid(AccessRequest {
            title: "Allow SSH sign-in?".to_owned(),
            message: "Terminal wants to use your authentik account to sign in to an SSH host."
                .to_owned(),
            requesting_app: "Terminal".to_owned(),
            app_bundle: Some("/System/Applications/Utilities/Terminal.app".into()),
            authentik_host: "auth.example.com".to_owned(),
            username: "jdoe".to_owned(),
            profile_name: "work".to_owned(),
            reason: "sign in to an SSH host".to_owned(),
            command: "ssh prod-db-01.example.com".to_owned(),
            ..Default::default()
        });
        eprintln!("Result: {res}");
        process::exit(0);
    });

    let mtm = MainThreadMarker::new().expect("main runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.run();
}
