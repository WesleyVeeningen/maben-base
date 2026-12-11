//! Reads the version from the Mac app's Info.plist, so both apps always carry the same number.

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Info.plist");
    println!("cargo:rerun-if-changed={path}");
    let plist = std::fs::read_to_string(path).expect("Info.plist next to windows/");
    let version = plist
        .split("<key>CFBundleShortVersionString</key>")
        .nth(1)
        .and_then(|rest| rest.split("<string>").nth(1))
        .and_then(|rest| rest.split("</string>").next())
        .map(str::trim)
        .expect("CFBundleShortVersionString in Info.plist");
    println!("cargo:rustc-env=MABEN_VERSION={version}");
}
