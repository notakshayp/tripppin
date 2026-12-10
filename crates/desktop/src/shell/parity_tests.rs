//! The three readers of `hyprctl clients -j` (dock/hypr, overview, window manager) must agree on
//! what a window is. Our own apps open with an empty class, so each must map their title to the
//! same class the dock pin uses.

use super::{hypr, overview, wm};

const CLIENTS: &str = r#"[
 {"address":"0xa1","mapped":true,"hidden":false,"at":[0,40],"size":[1280,640],"workspace":{"id":1,"name":"1"},
  "floating":false,"class":"","title":"Settings","fullscreen":0},
 {"address":"0xa2","mapped":true,"hidden":false,"at":[10,50],"size":[800,500],"workspace":{"id":2,"name":"2"},
  "floating":true,"class":"tripppin-desktop","title":"Ask","fullscreen":0},
 {"address":"0xa3","mapped":true,"hidden":false,"at":[0,0],"size":[1920,1080],"workspace":{"id":1,"name":"1"},
  "floating":false,"class":"kitty","title":"zsh","fullscreen":0},
 {"address":"0xa4","mapped":false,"hidden":false,"at":[0,0],"size":[10,10],"workspace":{"id":1,"name":"1"},
  "floating":false,"class":"ghost","title":"not shown yet","fullscreen":0}
]"#;

fn sorted(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
    v.sort();
    v
}

#[test]
fn all_three_readers_agree_on_which_windows_exist_and_their_classes() {
    let a = sorted(hypr::parse_clients(CLIENTS).into_iter().map(|c| (c.address, c.class)).collect());
    let b = sorted(overview::parse_wins(CLIENTS).into_iter().map(|w| (w.address, w.class)).collect());
    let c = sorted(wm::parse_wins(CLIENTS).into_iter().map(|w| (w.addr, w.class)).collect());
    let want = vec![
        ("0xa1".to_string(), "tripppin-settings".to_string()),
        ("0xa2".to_string(), "tripppin-ask".to_string()),
        ("0xa3".to_string(), "kitty".to_string()),
    ];
    assert_eq!(a, want, "hypr::parse_clients");
    assert_eq!(b, want, "overview::parse_wins");
    assert_eq!(c, want, "wm::parse_wins");
}

#[test]
fn a_window_with_no_class_and_an_unknown_title_is_not_invented() {
    assert_eq!(hypr::canon_class("", "Something else"), "");
    assert_eq!(hypr::canon_class("", "Settings"), "tripppin-settings");
    assert_eq!(hypr::canon_class("", "Ask"), "tripppin-ask");
}
