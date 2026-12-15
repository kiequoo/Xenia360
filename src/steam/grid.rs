//! SteamGridDB: the artwork of a game's Steam shortcut (portrait, wide
//! capsule with the game's name, hero and logo). Each user brings their own free API key
//! (steamgriddb.com › Preferences › API); nothing is embedded. Without a key,
//! or when the site has nothing for a kind, the caller keeps the local art.

use super::{Artwork, Image};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

const API: &str = "https://www.steamgriddb.com/api/v2";
const KEY_ENV: &str = "STEAMGRIDDB_API_KEY";
const TIMEOUT: Duration = Duration::from_secs(15);

/// The key to use: the one set in Settings, else `STEAMGRIDDB_API_KEY`, else
/// `~/.config/xenia360/steamgriddb-key`.
pub fn key(configured: Option<&str>) -> Option<String> {
    let clean = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    configured
        .and_then(clean)
        .or_else(|| std::env::var(KEY_ENV).ok().and_then(|v| clean(&v)))
        .or_else(|| key_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|v| clean(&v)))
}

fn key_file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("xenia360").join("steamgriddb-key"))
}

/// Where a key came from, for the Settings row.
pub fn key_source(configured: Option<&str>) -> &'static str {
    if configured.is_some_and(|k| !k.trim().is_empty()) {
        "Set"
    } else if key(None).is_some() {
        "From environment or file"
    } else {
        "Not set"
    }
}

fn get(client: &reqwest::blocking::Client, key: &str, url: &str) -> Result<Value, String> {
    let resp = client.get(url).bearer_auth(key).send().map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("SteamGridDB refused the API key".into());
    }
    resp.error_for_status().map_err(|e| e.to_string())?.json().map_err(|e| e.to_string())
}

/// The id of the best match for `title`.
fn search_id(body: &Value) -> Option<i64> {
    body.get("data")?.as_array()?.first()?.get("id")?.as_i64()
}

/// The image URL to use from a `grids` reply: the first static capsule.
fn first_url(body: &Value) -> Option<&str> {
    body.get("data")?
        .as_array()?
        .iter()
        .filter_map(|g| g.get("url").and_then(Value::as_str))
        .find(|u| u.starts_with("https://"))
}

fn extension(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "png"
    } else if lower.ends_with(".webp") {
        "webp"
    } else {
        "jpg"
    }
}

/// What SteamGridDB has for `title`: only the kinds it found are `Some`.
/// An unknown game gives an empty `Artwork`; a refused key is an error.
pub fn artwork(key: &str, title: &str) -> Result<Artwork, String> {
    let client = reqwest::blocking::Client::builder().timeout(TIMEOUT).build().map_err(|e| e.to_string())?;
    let mut term = reqwest::Url::parse(API).map_err(|e| e.to_string())?;
    term.path_segments_mut().map_err(|_| "bad url")?.extend(["search", "autocomplete", title]);
    let Some(id) = search_id(&get(&client, key, term.as_str())?) else { return Ok(Artwork::default()) };
    // One kind failing (or missing) leaves just that kind to the caller.
    let one = |kind: &str, query: &str| -> Option<Image> {
        let body = get(&client, key, &format!("{API}/{kind}/game/{id}?{query}&nsfw=false&humor=false")).ok()?;
        let url = first_url(&body)?;
        let bytes = client.get(url).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()).ok()?;
        Some(Image { data: bytes.to_vec(), ext: extension(url).into() })
    };
    Ok(Artwork {
        portrait: one("grids", "dimensions=600x900,342x482&types=static"),
        banner: one("grids", "dimensions=920x430,460x215&types=static"),
        hero: one("heroes", "dimensions=1920x620,3840x1240&types=static"),
        logo: one("logos", "types=static"),
    })
}

// What SteamGridDB gave isn't something Xenia360 can rebuild when the
// shortcut is removed, so the bytes written are kept to recognise them.

fn remembered_path(game: &str, kind: &str) -> PathBuf {
    crate::config::app_data_dir().join("steam-art").join(format!("{:08x}-{kind}", super::crc32(game.as_bytes())))
}

fn kinds(art: &mut Artwork) -> [(&'static str, &mut Option<Image>); 4] {
    [("portrait", &mut art.portrait), ("banner", &mut art.banner), ("hero", &mut art.hero), ("logo", &mut art.logo)]
}

pub fn remember(game: &str, art: &Artwork) {
    let mut art = art.clone();
    for (kind, image) in kinds(&mut art) {
        let Some(image) = image else { continue };
        let path = remembered_path(game, kind);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path.with_extension(&image.ext), &image.data);
    }
}

pub fn recall(game: &str) -> Artwork {
    let mut art = Artwork::default();
    for (kind, slot) in kinds(&mut art) {
        let path = remembered_path(game, kind);
        *slot = ["jpg", "png", "webp"]
            .into_iter()
            .find_map(|ext| std::fs::read(path.with_extension(ext)).ok().map(|data| Image { data, ext: ext.into() }));
    }
    art
}

pub fn forget(game: &str) {
    for kind in ["portrait", "banner", "hero", "logo"] {
        let path = remembered_path(game, kind);
        for ext in ["jpg", "png", "webp"] {
            let _ = std::fs::remove_file(path.with_extension(ext));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_search_and_grid_replies() {
        assert_eq!(search_id(&json!({"success": true, "data": [{"id": 5247, "name": "Halo 3"}]})), Some(5247));
        assert_eq!(search_id(&json!({"success": true, "data": []})), None);
        let grids = json!({"data": [{"url": "http://insecure/x.png"}, {"url": "https://cdn2.steamgriddb.com/grid/a.PNG"}]});
        assert_eq!(first_url(&grids), Some("https://cdn2.steamgriddb.com/grid/a.PNG"));
        assert_eq!(first_url(&json!({"data": []})), None);
        assert_eq!(extension("https://x/a.PNG"), "png");
        assert_eq!(extension("https://x/a.webp"), "webp");
        assert_eq!(extension("https://x/a"), "jpg");
    }

    #[test]
    fn a_key_set_in_settings_wins_and_blanks_do_not_count() {
        assert_eq!(key(Some("  abc  ")).as_deref(), Some("abc"));
        assert_eq!(key_source(Some("abc")), "Set");
        assert_eq!(key_source(Some("   ")), key_source(None));
    }
}
