//! The CDP screencast parameters.

use super::*;

#[test]
fn native_resolution_screencast_has_no_artificial_fps_cap() {
    let command = ScreencastParams::default().command(7);
    assert_eq!(command["method"], "Page.startScreencast");
    assert_eq!(command["id"], 7);
    let params = &command["params"];
    assert_eq!(params["maxWidth"], 0);
    assert_eq!(params["maxHeight"], 0);
    assert_eq!(params["everyNthFrame"], 1);
    assert_eq!(params["format"], "jpeg");
}
