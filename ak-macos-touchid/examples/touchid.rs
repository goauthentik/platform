use ak_macos_touchid::{AccessRequest, authenticate_with_touchid};

fn main() {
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
}
