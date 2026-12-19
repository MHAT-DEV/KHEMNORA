//! Branding assets used by the Windows executable, installers and UI.

use serde_json::Value;

const ICO: &[u8] = include_bytes!("../icons/icon.ico");
const PNG: &[u8] = include_bytes!("../icons/icon.png");
const SVG: &str = include_str!("../icons/khemnora-icon.svg");
const CONFIG: &str = include_str!("../tauri.conf.json");

#[test]
fn windows_icon_contains_multiple_high_dpi_sizes() {
    // ICONDIR: reserved=0, type=1 (icon), count.
    assert_eq!(&ICO[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([ICO[4], ICO[5]]);
    assert!(count >= 5, "expected a multi-size ICO, got {count} images");
}

#[test]
fn png_and_svg_brand_assets_are_valid() {
    assert_eq!(&PNG[..8], b"\x89PNG\r\n\x1a\n");
    assert!(SVG.contains("viewBox=\"0 0 512 512\""));
    // The application icon is a symbol: no typography.
    assert!(!SVG.contains("<text"));
}

#[test]
fn tauri_bundle_metadata_points_at_the_brand_assets() {
    let config: Value = serde_json::from_str(CONFIG).expect("tauri.conf.json");
    assert_eq!(config["productName"], "KHEMNORA");
    let icons = config["bundle"]["icon"]
        .as_array()
        .expect("bundle icon list");
    let names: Vec<&str> = icons.iter().filter_map(Value::as_str).collect();
    for expected in ["icons/icon.ico", "icons/icon.icns", "icons/32x32.png"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    assert_eq!(config["bundle"]["publisher"], "KHEMNORA contributors");
    assert_eq!(config["bundle"]["category"], "DeveloperTool");
}
