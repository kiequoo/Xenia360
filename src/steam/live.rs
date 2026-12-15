//! Steam's running client, reached through its remote-debugging endpoint.
//!
//! `shortcuts.vdf` is only read when Steam starts and is rewritten when it
//! exits, so a running Steam can't be changed through the file. Steam's
//! interface (CEF) can be: with remote debugging on, its `SharedJSContext`
//! page is reachable over the Chrome DevTools protocol on `127.0.0.1:8080`,
//! and `SteamClient.Apps` there adds, names and removes shortcuts and sets
//! their artwork. Decky Loader plugins (armada-emulation, OpenNOW, EmuDecky,
//! SteamGridDB) drive the same calls: `AddShortcut(name, exe, startDir,
//! launchOptions)` → appid, `SetShortcutName`, `SetShortcutLaunchOptions`,
//! `SetCustomArtworkForApp(appid, base64, "png"|"jpg", assetType)` and
//! `RemoveShortcut(appid)`.
//!
//! Remote debugging is on when `<Steam>/.cef-enable-remote-debugging` exists
//! at Steam's start (SteamOS and Armada OS create it; elsewhere
//! [`enable_debugging`] does, which takes effect at the next start).
//!
//! Everything here blocks: call it from a worker, never the UI thread.

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tungstenite::Message;

const HOST: &str = "127.0.0.1";
const PORT: u16 = 8080;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// The marker file Steam looks for at start.
const DEBUG_MARKER: &str = ".cef-enable-remote-debugging";

/// `SetCustomArtworkForApp`'s fourth argument (as SteamGridDB's Decky plugin
/// passes it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asset {
    Portrait = 0,
    Hero = 1,
    Logo = 2,
    Banner = 3,
}

/// The WebSocket address of Steam's `SharedJSContext`, when remote debugging
/// is on and Steam is up.
pub fn endpoint() -> Option<String> {
    let client = reqwest::blocking::Client::builder().timeout(CONNECT_TIMEOUT).build().ok()?;
    let list: Value = client.get(format!("http://{HOST}:{PORT}/json")).send().ok()?.json().ok()?;
    shared_context(&list)
}

/// The `SharedJSContext` entry of the endpoint's target list.
fn shared_context(list: &Value) -> Option<String> {
    list.as_array()?
        .iter()
        .find(|t| t["title"] == "SharedJSContext")
        .and_then(|t| t["webSocketDebuggerUrl"].as_str())
        .map(str::to_owned)
}

/// Make Steam start with remote debugging next time.
pub fn enable_debugging(steam_root: &Path) -> Result<PathBuf, String> {
    let marker = steam_root.join(DEBUG_MARKER);
    std::fs::write(&marker, b"").map_err(|e| format!("Could not create {}: {e}", marker.display()))?;
    Ok(marker)
}

/// Has the marker been created (Steam may not have been restarted since)?
pub fn debugging_enabled(steam_root: &Path) -> bool {
    steam_root.join(DEBUG_MARKER).exists()
}

/// Run `expression` in Steam's interface and return its value (promises are
/// awaited).
fn evaluate(url: &str, expression: &str) -> Result<Value, String> {
    let addr = (HOST, PORT)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .next()
        .ok_or("no address for Steam's debugging port")?;
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| format!("Steam didn't answer: {e}"))?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT)).map_err(|e| e.to_string())?;
    let (mut socket, _) = tungstenite::client(url, stream).map_err(|e| format!("Steam refused the connection: {e}"))?;
    let request = json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": { "expression": expression, "awaitPromise": true, "returnByValue": true },
    });
    socket.send(Message::text(request.to_string())).map_err(|e| e.to_string())?;
    let result = loop {
        match socket.read().map_err(|e| format!("Steam stopped answering: {e}"))? {
            Message::Text(text) => {
                let Ok(reply) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                // Other messages are protocol events.
                if reply["id"] == 1 {
                    break reply;
                }
            }
            Message::Close(_) => return Err("Steam closed the connection".into()),
            _ => {}
        }
    };
    let _ = socket.close(None);
    parse_reply(&result)
}

/// The value of a `Runtime.evaluate` reply, or why it failed.
fn parse_reply(reply: &Value) -> Result<Value, String> {
    if let Some(message) = reply["error"]["message"].as_str() {
        return Err(message.to_owned());
    }
    let result = &reply["result"];
    if let Some(details) = result.get("exceptionDetails") {
        let text = details["exception"]["description"]
            .as_str()
            .or_else(|| details["exception"]["value"].as_str())
            .or_else(|| details["text"].as_str())
            .unwrap_or("an error in Steam");
        return Err(text.lines().next().unwrap_or(text).to_owned());
    }
    Ok(result["result"]["value"].clone())
}

/// A JavaScript string literal.
fn js(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

fn add_script(name: &str, exe: &str, start_dir: &str, launch_options: &str) -> String {
    let (name, exe, start_dir, options) = (js(name), js(exe), js(start_dir), js(launch_options));
    format!(
        "(async () => {{
  const apps = SteamClient.Apps;
  if (!apps || !apps.AddShortcut) throw new Error('Steam has no shortcut API');
  const id = Number(await apps.AddShortcut({name}, {exe}, {start_dir}, {options}));
  if (!id) throw new Error('Steam did not create the shortcut');
  // New shortcuts come up named after the executable.
  if (apps.SetShortcutName) apps.SetShortcutName(id, {name});
  if (apps.SetShortcutLaunchOptions) apps.SetShortcutLaunchOptions(id, {options});
  else if (apps.SetAppLaunchOptions) apps.SetAppLaunchOptions(id, {options});
  return id;
}})()"
    )
}

fn artwork_script(appid: u32, ext: &str, asset: Asset, base64: &str) -> String {
    format!(
        "(async () => {{ await SteamClient.Apps.SetCustomArtworkForApp({appid}, {}, {}, {}); return true; }})()",
        js(base64),
        js(ext),
        asset as u8
    )
}

fn remove_script(appid: u32) -> String {
    format!("(async () => {{ SteamClient.Apps.RemoveShortcut({appid}); return true; }})()")
}

/// Add a shortcut to the running Steam. Returns its appid.
pub fn add_shortcut(url: &str, name: &str, exe: &str, start_dir: &str, launch_options: &str) -> Result<u32, String> {
    let value = evaluate(url, &add_script(name, exe, start_dir, launch_options))?;
    value
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .filter(|&id| id != 0)
        .ok_or_else(|| "Steam did not return the shortcut's id".to_string())
}

/// Give a shortcut one piece of library artwork.
pub fn set_artwork(url: &str, appid: u32, ext: &str, asset: Asset, data: &[u8]) -> Result<(), String> {
    evaluate(url, &artwork_script(appid, ext, asset, &STANDARD.encode(data))).map(|_| ())
}

/// Remove a shortcut from the running Steam.
pub fn remove_shortcut(url: &str, appid: u32) -> Result<(), String> {
    evaluate(url, &remove_script(appid)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_shared_context() {
        let list = json!([
            { "title": "Steam Big Picture Mode", "webSocketDebuggerUrl": "ws://127.0.0.1:8080/devtools/page/A" },
            { "title": "SharedJSContext", "webSocketDebuggerUrl": "ws://127.0.0.1:8080/devtools/page/B" },
        ]);
        assert_eq!(shared_context(&list).as_deref(), Some("ws://127.0.0.1:8080/devtools/page/B"));
        assert_eq!(shared_context(&json!([{ "title": "Other" }])), None);
        assert_eq!(shared_context(&json!({})), None);
    }

    #[test]
    fn replies_give_a_value_or_the_reason() {
        let ok = json!({ "id": 1, "result": { "result": { "type": "number", "value": 2863311530u64 } } });
        assert_eq!(parse_reply(&ok).unwrap(), json!(2863311530u64));
        let thrown = json!({ "id": 1, "result": {
            "result": { "type": "object" },
            "exceptionDetails": { "text": "Uncaught (in promise)", "exception": { "description": "Error: Steam has no shortcut API\n    at <anonymous>:3:9" } },
        } });
        assert_eq!(parse_reply(&thrown).unwrap_err(), "Error: Steam has no shortcut API");
        let refused = json!({ "id": 1, "error": { "code": -32601, "message": "'Runtime.evaluate' wasn't found" } });
        assert_eq!(parse_reply(&refused).unwrap_err(), "'Runtime.evaluate' wasn't found");
    }

    #[test]
    fn values_are_escaped_into_the_script() {
        let script = add_script("Halo \"3\"", "/a b/xenia360", "\"/a b\"", "%command% --launch '/g/it\\'s.iso'");
        assert!(script.contains(r#"AddShortcut("Halo \"3\"", "/a b/xenia360", "\"/a b\"", "%command% --launch '/g/it\\'s.iso'")"#));
        // A name can't end the string literal and run code.
        let script = add_script("x\"); alert(1); (\"", "e", "d", "o");
        assert!(script.contains(r#""x\"); alert(1); (\"""#));
        assert_eq!(artwork_script(7, "png", Asset::Hero, "QUJD"), "(async () => { await SteamClient.Apps.SetCustomArtworkForApp(7, \"QUJD\", \"png\", 1); return true; })()");
        assert!(remove_script(7).contains("RemoveShortcut(7)"));
    }

    /// Against a real Steam (run by hand, e.g. over `ssh -L 8080:127.0.0.1:8080`):
    /// `cargo test live_steam -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a running Steam with remote debugging on 127.0.0.1:8080"]
    fn live_steam_adds_names_and_removes_a_shortcut() {
        let url = endpoint().expect("Steam's debugging endpoint");
        let options = "/usr/libexec/armada/armada-game-launch %command% --launch '/x/y z.iso'";
        let id = add_shortcut(&url, "Xenia360 live test", "/usr/bin/true", "/usr/bin", options).unwrap();
        println!("appid {id}");
        // Steam's library takes a moment to show a new shortcut.
        let mut seen = json!(null);
        for _ in 0..20 {
            seen = evaluate(&url, &format!("(async () => {{ const o = appStore.GetAppOverviewByAppID({id}); return o ? o.display_name : null; }})()")).unwrap();
            if !seen.is_null() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("name in Steam: {seen}");
        let png: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01,
            0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41,
            0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00,
            0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        set_artwork(&url, id, "png", Asset::Portrait, png).unwrap();
        remove_shortcut(&url, id).unwrap();
        // Steam drops it a moment later.
        let mut gone = json!(false);
        for _ in 0..20 {
            gone = evaluate(&url, &format!("(async () => !appStore.GetAppOverviewByAppID({id}))()")).unwrap();
            if gone == json!(true) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        println!("gone: {gone}");
        assert_eq!(gone, json!(true), "the shortcut should leave Steam's library");
        assert_eq!(seen, json!("Xenia360 live test"));
    }
}
