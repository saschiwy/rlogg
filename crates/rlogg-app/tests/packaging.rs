//! Packaging metadata must stay in sync with the crate.

const METAINFO: &str = include_str!("../../../assets/linux/io.github.saschiwy.rlogg.metainfo.xml");
const DESKTOP: &str = include_str!("../../../assets/linux/rlogg.desktop");

#[test]
fn metainfo_lists_the_current_version_first() {
    let first = METAINFO
        .split("<release version=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("metainfo has a <release> entry");
    assert_eq!(
        first,
        env!("CARGO_PKG_VERSION"),
        "add a <release> entry for this version to the metainfo file"
    );
}

#[test]
fn desktop_entry_matches_app_id_and_icon() {
    // the window app id ("rlogg", see main.rs) must match the desktop file name and icon
    assert!(METAINFO.contains("<launchable type=\"desktop-id\">rlogg.desktop</launchable>"));
    assert!(DESKTOP.lines().any(|l| l == "Icon=rlogg"));
    assert!(DESKTOP.lines().any(|l| l == "StartupWMClass=rlogg"));
}
