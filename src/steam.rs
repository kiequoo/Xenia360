//! A Steam library shortcut for Xenia360 itself, so it starts from Steam
//! (and Gaming Mode on SteamOS-like systems such as Bazzite).
//!
//! Steam keeps non-Steam shortcuts in `<Steam>/userdata/<account>/config/
//! shortcuts.vdf`, a binary KeyValues file. The format and fields follow the
//! readers and writers used by Steam ROM Manager (`steam-shortcut-editor`
//! `lib/parser.js`, `lib/writer.js`, `lib/constants.js`; SRM
//! `src/lib/helpers/steam/generate-app-id.ts`, `src/lib/vdf-shortcuts-file.ts`):
//!
//! - Each field is a type byte (`0x00` object, `0x01` string, `0x02` little-
//!   endian i32), a NUL-terminated name, then the value; strings end in NUL
//!   and every object (the file included) ends with `0x08`.
//! - The root holds `shortcuts`, an object whose entries are keyed "0",
//!   "1", ... Steam's own entries spell names `AppName`/`Exe`; others use
//!   `appname`/`exe`, so names are matched without regard to case.
//! - `appid` is `crc32(exe + appname) | 0x80000000` as a signed 32-bit value,
//!   with `exe` exactly as stored (quoted).
//! - Steam rewrites the file when it exits and doesn't reload it while
//!   running, so the file is only edited while Steam is closed. Anything the
//!   parser doesn't understand stops the change, so the file is never
//!   rewritten with data lost.
//!
//! While Steam runs, shortcuts go through its own client instead (`live`).
//! [`add`] and [`remove`] pick the way: the file when Steam is closed (always
//! available, picked up at Steam's next start), the live client when it is
//! running with remote debugging, and neither (a clear error) otherwise.

pub mod grid;
pub mod live;

use std::fs;
use std::path::{Path, PathBuf};

const TYPE_OBJECT: u8 = 0x00;
const TYPE_STRING: u8 = 0x01;
const TYPE_INT: u8 = 0x02;
const OBJECT_END: u8 = 0x08;

/// The name shown in Steam.
pub const APP_NAME: &str = "Xenia360";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kv {
    Str(String),
    Int(i32),
    Obj(Vec<(String, Kv)>),
}

impl Kv {
    fn get(&self, name: &str) -> Option<&Kv> {
        match self {
            Kv::Obj(fields) => fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v),
            _ => None,
        }
    }

    fn str_field(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            Kv::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// Parse a whole shortcuts file (the root object, without a leading type).
pub fn parse(bytes: &[u8]) -> Result<Kv, String> {
    let mut i = 0;
    let root = parse_object(bytes, &mut i)?;
    if i != bytes.len() {
        return Err(format!("unexpected data after byte {i}"));
    }
    Ok(root)
}

fn parse_cstr(bytes: &[u8], i: &mut usize) -> Result<String, String> {
    let start = *i;
    let len = bytes[start..].iter().position(|&b| b == 0).ok_or("unterminated string")?;
    *i = start + len + 1;
    String::from_utf8(bytes[start..start + len].to_vec()).map_err(|_| "a name or value isn't UTF-8".to_string())
}

fn parse_object(bytes: &[u8], i: &mut usize) -> Result<Kv, String> {
    let mut fields = Vec::new();
    loop {
        let ty = *bytes.get(*i).ok_or("the file ends inside an object")?;
        *i += 1;
        if ty == OBJECT_END {
            return Ok(Kv::Obj(fields));
        }
        let name = parse_cstr(bytes, i)?;
        let value = match ty {
            TYPE_OBJECT => parse_object(bytes, i)?,
            TYPE_STRING => Kv::Str(parse_cstr(bytes, i)?),
            TYPE_INT => {
                let raw = bytes.get(*i..*i + 4).ok_or("the file ends inside a number")?;
                *i += 4;
                Kv::Int(i32::from_le_bytes(raw.try_into().expect("4 bytes")))
            }
            other => return Err(format!("unknown field type 0x{other:02x} for \"{name}\"")),
        };
        fields.push((name, value));
    }
}

/// Serialize a root object (inverse of [`parse`]).
pub fn write(root: &Kv) -> Vec<u8> {
    let mut out = Vec::new();
    if let Kv::Obj(fields) = root {
        write_fields(fields, &mut out);
    }
    out
}

fn write_fields(fields: &[(String, Kv)], out: &mut Vec<u8>) {
    for (name, value) in fields {
        let ty = match value {
            Kv::Obj(_) => TYPE_OBJECT,
            Kv::Str(_) => TYPE_STRING,
            Kv::Int(_) => TYPE_INT,
        };
        out.push(ty);
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        match value {
            Kv::Obj(inner) => write_fields(inner, out),
            Kv::Str(s) => {
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            Kv::Int(n) => out.extend_from_slice(&n.to_le_bytes()),
        }
    }
    out.push(OBJECT_END);
}

/// CRC-32 (IEEE 802.3, reflected, as zlib's `crc32`).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The `appid` Steam stores for a shortcut.
pub fn shortcut_appid(exe: &str, app_name: &str) -> i32 {
    (crc32(format!("{exe}{app_name}").as_bytes()) | 0x8000_0000) as i32
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// A shortcut to put into Steam: Xenia360 itself, or one game started by
/// `xenia360 --launch <game>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    pub name: String,
    pub exe: PathBuf,
    /// Steam's launch options (`%command%` is the executable).
    pub launch_options: String,
    pub icon: Option<PathBuf>,
}

impl Spec {
    /// Xenia360's own entry.
    pub fn dashboard(exe: &Path, icon: Option<&Path>) -> Spec {
        Spec { name: APP_NAME.into(), exe: exe.to_path_buf(), launch_options: String::new(), icon: icon.map(Path::to_path_buf) }
    }

    /// One game: Steam starts Xenia360 with `--launch`, so Steam's per-game
    /// settings and plugins (frame limit, TDP, Vela, controller layout) belong
    /// to that game. `wrapper` is a launch-option prefix such as Armada OS's
    /// `armada-game-launch`.
    pub fn game(name: &str, exe: &Path, icon: Option<&Path>, game_path: &Path, wrapper: Option<&str>) -> Spec {
        let launch = format!("{LAUNCH_FLAG} {}", shell_quote(&game_path.to_string_lossy()));
        let launch_options = match wrapper {
            Some(w) => format!("{w} %command% {launch}"),
            None => launch,
        };
        Spec { name: name.into(), exe: exe.to_path_buf(), launch_options, icon: icon.map(Path::to_path_buf) }
    }

    /// The `appid` of the file entry.
    #[cfg(test)]
    pub fn appid(&self) -> i32 {
        shortcut_appid(&quoted(&self.exe), &self.name)
    }

    /// The entry for `shortcuts.vdf` (fields as Steam ROM Manager writes
    /// them, with the name casing Steam itself uses).
    pub fn entry(&self) -> Kv {
        let exe_q = quoted(&self.exe);
        let start = self.exe.parent().map(quoted).unwrap_or_default();
        Kv::Obj(vec![
            ("appid".into(), Kv::Int(shortcut_appid(&exe_q, &self.name))),
            ("AppName".into(), Kv::Str(self.name.clone())),
            ("Exe".into(), Kv::Str(exe_q)),
            ("StartDir".into(), Kv::Str(start)),
            ("icon".into(), Kv::Str(self.icon.as_ref().map(|p| p.display().to_string()).unwrap_or_default())),
            ("LaunchOptions".into(), Kv::Str(self.launch_options.clone())),
            ("IsHidden".into(), Kv::Int(0)),
            ("AllowDesktopConfig".into(), Kv::Int(1)),
            ("AllowOverlay".into(), Kv::Int(1)),
            ("tags".into(), Kv::Obj(Vec::new())),
        ])
    }
}

/// The flag that makes Xenia360 start one game and nothing else.
pub const LAUNCH_FLAG: &str = "--launch";

/// A launch-option argument Steam's shell reads as one word (Windows reads
/// the options as a command line, where double quotes do it).
fn shell_quote(text: &str) -> String {
    if cfg!(windows) {
        format!("\"{}\"", text.replace('"', "\\\""))
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// The entry Xenia360's own shortcut is stored as.
#[cfg(test)]
pub fn shortcut_entry(exe: &Path, icon: Option<&Path>) -> Kv {
    Spec::dashboard(exe, icon).entry()
}

fn entry_appid(entry: &Kv) -> Option<i32> {
    match entry.get("appid")? {
        Kv::Int(id) => Some(*id),
        _ => None,
    }
}

fn launch_options(entry: &Kv) -> &str {
    entry.str_field("launchoptions").unwrap_or("")
}

/// Xenia360's own entry (any executable path, as it may have moved).
fn is_ours(entry: &Kv) -> bool {
    entry.str_field("appname").is_some_and(|n| n == APP_NAME) && !launch_options(entry).contains(LAUNCH_FLAG)
}

/// Is `entry` the shortcut `wanted` describes? Same appid, or the same
/// launch options (a game whose executable moved), or both are Xenia360's own.
fn same_shortcut(entry: &Kv, wanted: &Kv) -> bool {
    let options = launch_options(wanted);
    (is_ours(entry) && is_ours(wanted))
        || (entry_appid(entry).is_some() && entry_appid(entry) == entry_appid(wanted))
        || (options.contains(LAUNCH_FLAG) && launch_options(entry) == options)
}

fn shortcut_list(root: &mut Kv) -> Result<&mut Vec<(String, Kv)>, String> {
    let Kv::Obj(fields) = root else { return Err("the file isn't an object".into()) };
    if !fields.iter().any(|(k, _)| k.eq_ignore_ascii_case("shortcuts")) {
        fields.push(("shortcuts".into(), Kv::Obj(Vec::new())));
    }
    match fields.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("shortcuts")) {
        Some((_, Kv::Obj(list))) => Ok(list),
        _ => Err("\"shortcuts\" isn't an object".into()),
    }
}

/// Steam keys list entries "0", "1", ...: renumber after a removal.
fn renumber(list: &mut [(String, Kv)]) {
    for (i, (key, _)) in list.iter_mut().enumerate() {
        *key = i.to_string();
    }
}

/// Add `entry`, or replace an earlier one for the same program (a moved
/// executable included). Returns true when an entry was replaced.
pub fn upsert(root: &mut Kv, entry: Kv) -> Result<bool, String> {
    let list = shortcut_list(root)?;
    let replaced = match list.iter_mut().find(|(_, e)| same_shortcut(e, &entry)) {
        Some((_, existing)) => {
            *existing = entry;
            true
        }
        None => {
            list.push((list.len().to_string(), entry));
            false
        }
    };
    renumber(list);
    Ok(replaced)
}

/// Remove Xenia360's own entry. Returns true when one was there.
#[cfg(test)]
pub fn remove(root: &mut Kv) -> Result<bool, String> {
    remove_matching(root, &Spec::dashboard(Path::new(""), None).entry())
}

/// Remove the entry `wanted` describes. Returns true when one was there.
pub fn remove_matching(root: &mut Kv, wanted: &Kv) -> Result<bool, String> {
    let list = shortcut_list(root)?;
    let before = list.len();
    list.retain(|(_, e)| !same_shortcut(e, wanted));
    renumber(list);
    Ok(list.len() != before)
}

/// Where Steam is installed for this user.
pub fn steam_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        // `reg query HKCU\Software\Valve\Steam /v SteamPath` prints
        // "SteamPath    REG_SZ    c:/program files (x86)/steam".
        let out = std::process::Command::new("reg")
            .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let path = text.lines().find_map(|l| l.split_once("REG_SZ").map(|(_, v)| v.trim().to_string()))?;
        Some(PathBuf::from(path)).filter(|p| p.join("userdata").is_dir())
    }
    #[cfg(not(windows))]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        [
            data.join("Steam"),
            home.join(".steam/steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ]
        .into_iter()
        .find(|p| p.join("userdata").is_dir())
    }
}

/// The account folder: the most recent login in `config/loginusers.vdf`
/// (SteamID64 minus 76561197960265728 is the folder name), else the only
/// account folder there is.
pub fn account_dir(steam: &Path) -> Result<PathBuf, String> {
    let userdata = steam.join("userdata");
    let accounts: Vec<PathBuf> = fs::read_dir(&userdata)
        .map_err(|e| format!("Could not read Steam's userdata folder: {e}"))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.parse::<u64>().is_ok_and(|v| v > 0)))
        .collect();
    if let Some(id) = fs::read_to_string(steam.join("config/loginusers.vdf")).ok().and_then(|t| most_recent_account(&t)) {
        let dir = userdata.join(id.to_string());
        if dir.is_dir() {
            return Ok(dir);
        }
    }
    match accounts.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err("Sign in to Steam once first".into()),
        _ => Err("Steam has several accounts and none is marked as the most recent".into()),
    }
}

/// Account ID of the `"MostRecent" "1"` login in a text `loginusers.vdf`.
pub fn most_recent_account(text: &str) -> Option<u64> {
    const BASE: u64 = 76_561_197_960_265_728;
    let mut current: Option<u64> = None;
    for line in text.lines() {
        let tokens: Vec<&str> = line.split('"').map(str::trim).filter(|t| !t.is_empty()).collect();
        match tokens.as_slice() {
            [id] if id.len() == 17 && id.chars().all(|c| c.is_ascii_digit()) => current = id.parse().ok(),
            [key, value] if key.eq_ignore_ascii_case("MostRecent") && *value == "1" => {
                return current.and_then(|id| id.checked_sub(BASE));
            }
            _ => {}
        }
    }
    None
}

pub fn shortcuts_file(account: &Path) -> PathBuf {
    account.join("config").join("shortcuts.vdf")
}

/// Is Steam running? (Changes must wait until it is closed.)
pub fn steam_running() -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq steam.exe", "/NH"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("steam.exe"))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let Ok(dir) = fs::read_dir("/proc") else { return false };
        dir.filter_map(Result::ok).any(|e| {
            e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
                && fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == "steam")
        })
    }
}

/// Read `file` (missing = empty), apply `change`, and write it back through
/// a temporary file, keeping the previous version as `shortcuts.vdf.xenia360-backup`.
pub fn edit_file(file: &Path, change: impl FnOnce(&mut Kv) -> Result<bool, String>) -> Result<bool, String> {
    let mut root = match fs::read(file) {
        Ok(bytes) => parse(&bytes).map_err(|e| format!("Steam's shortcuts file couldn't be read ({e}), so it was left alone"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kv::Obj(vec![("shortcuts".into(), Kv::Obj(Vec::new()))]),
        Err(e) => return Err(format!("Could not open Steam's shortcuts file: {e}")),
    };
    let changed = change(&mut root)?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    }
    if file.exists() {
        fs::copy(file, file.with_extension("vdf.xenia360-backup")).map_err(|e| format!("Could not back up Steam's shortcuts file: {e}"))?;
    }
    let tmp = file.with_extension("vdf.xenia360-tmp");
    fs::write(&tmp, write(&root)).map_err(|e| format!("Could not write Steam's shortcuts file: {e}"))?;
    fs::rename(&tmp, file).map_err(|e| format!("Could not replace Steam's shortcuts file: {e}"))?;
    Ok(changed)
}

/// Whether Xenia360 is in Steam, and with its library artwork.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotAdded,
    Added { appid: u32, artwork: bool },
}

/// Is Xenia360 in Steam? None when Steam or its account isn't found.
pub fn status() -> Option<Result<Status, String>> {
    let steam = steam_root()?;
    let account = match account_dir(&steam) {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    // Added to the running Steam, which hasn't written the file yet.
    let live = || Registry::load().appid(DASHBOARD_KEY).filter(|_| steam_running()).map(|appid| Status::Added { appid, artwork: true });
    Some(match fs::read(shortcuts_file(&account)) {
        Ok(bytes) => parse(&bytes).map(|root| match our_appid(&root) {
            Some(appid) => Status::Added { appid, artwork: has_artwork(&account, appid) },
            None => live().unwrap_or(Status::NotAdded),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(live().unwrap_or(Status::NotAdded)),
        Err(e) => Err(e.to_string()),
    })
}

/// The `appid` Steam stored for Xenia360's entry, as the unsigned number
/// grid files are named with (SRM `shortenAppId`).
pub fn our_appid(root: &Kv) -> Option<u32> {
    let Some(Kv::Obj(list)) = root.get("shortcuts") else { return None };
    list.iter().find(|(_, e)| is_ours(e)).and_then(|(_, e)| match e.get("appid")? {
        Kv::Int(id) => Some(*id as u32),
        _ => None,
    })
}

// --- Library artwork -----------------------------------------------------------
//
// Steam looks for a shortcut's artwork in `userdata/<account>/config/grid/`
// as `<appid>` + a suffix per kind (SRM `artworkIdDict`: "p" portrait 600x900,
// "" banner 920x430, "_hero" 1920x620, "_logo"), with any image extension
// (SRM `image-extensions.ts`). `<appid>.json` places the logo; current Steam
// clients leave a shortcut's logo blank without it (SRM writes this default).
// The images are Xenia360's own, made by tools/steam-art.py from logo.svg.

const ARTWORK: [(&str, &str, &[u8]); 4] = [
    ("p", "jpg", include_bytes!("../ui/assets/steam/portrait.jpg")),
    ("", "jpg", include_bytes!("../ui/assets/steam/banner.jpg")),
    ("_hero", "jpg", include_bytes!("../ui/assets/steam/hero.jpg")),
    ("_logo", "png", include_bytes!("../ui/assets/steam/logo.png")),
];
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "tga"];
/// SRM `defaultLogoPosition`, written the way `fs.outputJson(…, {spaces: "\t"})` does.
const LOGO_POSITION: &str = "{\n\t\"nVersion\": 1,\n\t\"logoPosition\": {\n\t\t\"pinnedPosition\": \"BottomLeft\",\n\t\t\"nWidthPct\": 50,\n\t\t\"nHeightPct\": 50,\n\t\t\"nVersion\": 1\n\t}\n}\n";

pub fn grid_dir(account: &Path) -> PathBuf {
    account.join("config").join("grid")
}

/// An existing image for `<appid><suffix>`, whatever its extension.
fn existing_image(grid: &Path, appid: u32, suffix: &str) -> Option<PathBuf> {
    IMAGE_EXTENSIONS.iter().map(|ext| grid.join(format!("{appid}{suffix}.{ext}"))).find(|p| p.is_file())
}

/// Steam has a portrait for the shortcut (ours or the user's own).
pub fn has_artwork(account: &Path, appid: u32) -> bool {
    existing_image(&grid_dir(account), appid, "p").is_some()
}

/// Steam's wide capsule size.
const CAPSULE: (u32, u32) = (920, 430);

/// A wide capsule from a background: scaled to cover the capsule and cropped
/// at the centre, as a JPEG. Always the same bytes for the same image, so
/// what was written can be recognised when it is removed.
fn wide_capsule(background: &Path) -> Option<Image> {
    let fitted = image::open(background).ok()?.resize_to_fill(CAPSULE.0, CAPSULE.1, image::imageops::FilterType::Lanczos3);
    let mut data = Vec::new();
    image::DynamicImage::ImageRgb8(fitted.to_rgb8())
        .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90))
        .ok()?;
    Some(Image { data, ext: "jpg".into() })
}

fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("xenia360-tmp");
    fs::write(&tmp, data).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// One image for a shortcut's library artwork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub data: Vec<u8>,
    /// png, jpg, jpeg, webp or tga.
    pub ext: String,
}

impl Image {
    /// An image file, when it's a kind Steam takes.
    pub fn read(path: &Path) -> Option<Image> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            return None;
        }
        Some(Image { data: fs::read(path).ok()?, ext })
    }

    fn fixed(ext: &str, data: &[u8]) -> Image {
        Image { data: data.to_vec(), ext: ext.into() }
    }
}

/// The library artwork of a shortcut; `None` kinds are left to Steam.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Artwork {
    pub portrait: Option<Image>,
    pub banner: Option<Image>,
    pub hero: Option<Image>,
    pub logo: Option<Image>,
}

impl Artwork {
    /// Xenia360's own.
    pub fn dashboard() -> Artwork {
        let [portrait, banner, hero, logo] = ARTWORK.map(|(_, ext, data)| Some(Image::fixed(ext, data)));
        Artwork { portrait, banner, hero, logo }
    }

    /// A game's: its cover as the portrait and its background as the hero,
    /// and the wide capsule cut from the background (nothing else here has
    /// one). Steam draws the game's name itself where there is no logo.
    pub fn game(cover: Option<&Path>, background: Option<&Path>) -> Artwork {
        Artwork {
            portrait: cover.and_then(Image::read),
            banner: background.and_then(wide_capsule),
            hero: background.and_then(Image::read),
            ..Artwork::default()
        }
    }

    /// (file suffix, live kind, image) of the kinds present.
    /// Take every kind `other` has.
    pub fn overlay(&mut self, other: Artwork) {
        let Artwork { portrait, banner, hero, logo } = other;
        for (mine, theirs) in [(&mut self.portrait, portrait), (&mut self.banner, banner), (&mut self.hero, hero), (&mut self.logo, logo)] {
            if theirs.is_some() {
                *mine = theirs;
            }
        }
    }

    fn parts(&self) -> Vec<(&'static str, live::Asset, &Image)> {
        [
            ("p", live::Asset::Portrait, &self.portrait),
            ("", live::Asset::Banner, &self.banner),
            ("_hero", live::Asset::Hero, &self.hero),
            ("_logo", live::Asset::Logo, &self.logo),
        ]
        .into_iter()
        .filter_map(|(suffix, asset, image)| image.as_ref().map(|i| (suffix, asset, i)))
        .collect()
    }
}

/// Give the shortcut Xenia360's artwork. Kinds the user already has art for
/// (any extension) are left alone. Returns how many files were written.
pub fn write_artwork(account: &Path, appid: u32) -> Result<usize, String> {
    write_art(account, appid, &Artwork::dashboard())
}

/// Write `art` into the grid folder for `appid`, keeping what's there.
pub fn write_art(account: &Path, appid: u32, art: &Artwork) -> Result<usize, String> {
    let grid = grid_dir(account);
    fs::create_dir_all(&grid).map_err(|e| format!("Could not create {}: {e}", grid.display()))?;
    let mut written = 0;
    for (suffix, _, image) in art.parts() {
        if existing_image(&grid, appid, suffix).is_none() {
            write_new(&grid.join(format!("{appid}{suffix}.{}", image.ext)), &image.data)?;
            written += 1;
        }
    }
    if art.logo.is_some() {
        let position = grid.join(format!("{appid}.json"));
        if !position.exists() {
            write_new(&position, LOGO_POSITION.as_bytes())?;
            written += 1;
        }
    }
    Ok(written)
}

/// Remove the artwork `write_artwork` wrote: only files whose bytes are
/// still Xenia360's own, so artwork the user chose stays.
#[cfg(test)]
pub fn remove_artwork(account: &Path, appid: u32) {
    remove_art(account, appid, &Artwork::dashboard());
}

/// Remove the files of `art` written for `appid` that are still byte for
/// byte what was written.
pub fn remove_art(account: &Path, appid: u32, art: &Artwork) {
    let grid = grid_dir(account);
    let mut ours: Vec<(PathBuf, &[u8])> = art
        .parts()
        .into_iter()
        .map(|(suffix, _, image)| (grid.join(format!("{appid}{suffix}.{}", image.ext)), image.data.as_slice()))
        .collect();
    if art.logo.is_some() {
        ours.push((grid.join(format!("{appid}.json")), LOGO_POSITION.as_bytes()));
    }
    for (path, data) in ours {
        if fs::read(&path).is_ok_and(|bytes| bytes == data) {
            let _ = fs::remove_file(&path);
        }
    }
}

// --- What Xenia360 added ---------------------------------------------------------
//
// A shortcut added to the running Steam isn't in `shortcuts.vdf` until Steam
// next writes it, so what Xenia360 added is remembered here: by game path (or
// `DASHBOARD_KEY`), with the appid Steam gave and the launch options. It
// gives each game page its "In Steam" state and the appid to remove.

pub const DASHBOARD_KEY: &str = "dashboard";

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Registry {
    entries: std::collections::BTreeMap<String, Registered>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Registered {
    appid: u32,
    options: String,
}

impl Registry {
    fn file() -> PathBuf {
        crate::config::app_data_dir().join("steam-shortcuts.json")
    }

    pub fn load() -> Registry {
        Self::load_from(&Self::file())
    }

    fn load_from(path: &Path) -> Registry {
        fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::file())
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        }
        write_new(path, text.as_bytes())
    }

    pub fn appid(&self, key: &str) -> Option<u32> {
        self.entries.get(key).map(|e| e.appid)
    }

    pub fn insert(&mut self, key: &str, appid: u32, options: &str) {
        self.entries.insert(key.to_owned(), Registered { appid, options: options.to_owned() });
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }

    /// The games (by path) that are in Steam. With Steam closed the file is
    /// the truth, so a shortcut removed in Steam's own interface drops out.
    pub fn games(&self, file: Option<&Kv>) -> std::collections::HashSet<String> {
        self.entries
            .iter()
            .filter(|(key, _)| key.as_str() != DASHBOARD_KEY)
            .filter(|(_, e)| match file {
                Some(Kv::Obj(fields)) => fields
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("shortcuts"))
                    .is_some_and(|(_, list)| matches!(list, Kv::Obj(list) if list.iter().any(|(_, entry)| launch_options(entry) == e.options))),
                _ => true,
            })
            .map(|(key, _)| key.clone())
            .collect()
    }
}

/// The games in Steam (by path), from what Xenia360 added and, with Steam
/// closed, `shortcuts.vdf`.
pub fn games_in_steam() -> std::collections::HashSet<String> {
    let registry = Registry::load();
    let file = if steam_running() {
        None
    } else {
        steam_root()
            .and_then(|steam| account_dir(&steam).ok())
            .and_then(|account| fs::read(shortcuts_file(&account)).ok())
            .and_then(|bytes| parse(&bytes).ok())
    };
    registry.games(file.as_ref())
}

// --- Adding and removing --------------------------------------------------------

/// Why a shortcut couldn't be added or removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Steam is running without remote debugging: its shortcut list can't be
    /// changed until it is closed, or restarted with debugging on.
    NeedsDebugging,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NeedsDebugging => f.write_str("Steam is running. Close it, or allow shortcuts while it runs"),
            Error::Other(text) => f.write_str(text),
        }
    }
}

impl From<String> for Error {
    fn from(text: String) -> Self {
        Error::Other(text)
    }
}

impl From<&str> for Error {
    fn from(text: &str) -> Self {
        Error::Other(text.into())
    }
}

/// How shortcuts can be changed right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Steam is closed: edit `shortcuts.vdf`.
    File,
    /// Steam runs with remote debugging: use its client (the address).
    Live(String),
    /// Steam runs without it.
    NeedsDebugging,
}

pub fn mode() -> Mode {
    decide(steam_running(), live::endpoint)
}

fn decide(running: bool, endpoint: impl FnOnce() -> Option<String>) -> Mode {
    if !running {
        return Mode::File;
    }
    endpoint().map_or(Mode::NeedsDebugging, Mode::Live)
}

/// What adding did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub appid: u32,
    /// An entry for it was already there and was replaced.
    pub replaced: bool,
    /// Done in the running Steam (it shows at once), not in the file (Steam
    /// shows it after its next start).
    pub live: bool,
    /// Artwork that couldn't be added, for the message.
    pub artwork_error: Option<String>,
}

/// Put `spec` into Steam, with `art`. Steam closed: the file. Steam running
/// with remote debugging: its client. If Steam closes meanwhile, the file.
/// `known` is the appid a live add returned earlier, so asking twice doesn't
/// make two shortcuts. (A live add gets its appid from Steam, not from the
/// file's formula: it's random per shortcut, so it is remembered in the
/// [`Registry`].)
pub fn add(spec: &Spec, art: &Artwork, known: Option<u32>) -> Result<Added, Error> {
    match mode() {
        Mode::File => add_to_file(spec, art),
        Mode::Live(url) => match add_live(&url, spec, art, known) {
            Err(e) if !steam_running() => add_to_file(spec, art).map_err(|_| Error::Other(e)),
            other => other.map_err(Error::Other),
        },
        Mode::NeedsDebugging => Err(Error::NeedsDebugging),
    }
}

fn add_to_file(spec: &Spec, art: &Artwork) -> Result<Added, Error> {
    let steam = steam_root().ok_or("Steam isn't installed for this user")?;
    let account = account_dir(&steam)?;
    let file = shortcuts_file(&account);
    let mut appid = None;
    let replaced = edit_file(&file, |root| {
        let entry = spec.entry();
        appid = entry_appid(&entry).map(|id| id as u32);
        upsert(root, entry)
    })?;
    let appid = appid.ok_or("Steam's shortcut has no id")?;
    // The shortcut is in; artwork is a bonus, so its failure is only reported.
    let artwork_error = write_art(&account, appid, art).err();
    Ok(Added { appid, replaced, live: false, artwork_error })
}

fn add_live(url: &str, spec: &Spec, art: &Artwork, known: Option<u32>) -> Result<Added, String> {
    let exe = spec.exe.display().to_string();
    let start_dir = spec.exe.parent().map(|p| p.display().to_string()).unwrap_or_default();
    let appid = match known {
        Some(id) => id,
        None => live::add_shortcut(url, &spec.name, &exe, &start_dir, &spec.launch_options)?,
    };
    let mut artwork_error = None;
    for (_, asset, image) in art.parts() {
        if let Err(e) = live::set_artwork(url, appid, &image.ext, asset, &image.data) {
            artwork_error = Some(e);
            break;
        }
    }
    Ok(Added { appid, replaced: known.is_some(), live: true, artwork_error })
}

/// Take `spec` out of Steam (`appid` is the one a live add returned, if known).
/// Returns whether the shortcut was done live.
pub fn remove_spec(spec: &Spec, art: &Artwork, appid: Option<u32>) -> Result<bool, Error> {
    match mode() {
        Mode::File => remove_from_file(spec, art).map(|()| false),
        Mode::Live(url) => {
            let id = appid.or_else(|| file_appid(spec)).ok_or("Steam has no shortcut for it")?;
            match live::remove_shortcut(&url, id) {
                Ok(()) => {
                    // Steam leaves the artwork it was given in the grid folder.
                    if let Some(account) = steam_root().and_then(|steam| account_dir(&steam).ok()) {
                        remove_art(&account, id, art);
                    }
                    Ok(true)
                }
                Err(e) if !steam_running() => remove_from_file(spec, art).map(|()| false).map_err(|_| Error::Other(e)),
                Err(e) => Err(Error::Other(e)),
            }
        }
        Mode::NeedsDebugging => Err(Error::NeedsDebugging),
    }
}

/// The appid of `spec`'s entry in the file, if it's there.
fn file_appid(spec: &Spec) -> Option<u32> {
    let account = account_dir(&steam_root()?).ok()?;
    let Ok(mut root) = parse(&fs::read(shortcuts_file(&account)).ok()?) else { return None };
    let wanted = spec.entry();
    shortcut_list(&mut root).ok()?.iter().find(|(_, e)| same_shortcut(e, &wanted)).and_then(|(_, e)| entry_appid(e)).map(|id| id as u32)
}

fn remove_from_file(spec: &Spec, art: &Artwork) -> Result<(), Error> {
    let steam = steam_root().ok_or("Steam isn't installed for this user")?;
    let account = account_dir(&steam)?;
    let wanted = spec.entry();
    let mut appid = None;
    edit_file(&shortcuts_file(&account), |root| {
        appid = entry_appid(&wanted).map(|id| id as u32);
        remove_matching(root, &wanted)
    })?;
    if let Some(id) = appid {
        remove_art(&account, id, art);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_is_named_by_appid_and_keeps_the_users_own() {
        let account = tempfile::tempdir().unwrap();
        let grid = grid_dir(account.path());
        let exe = Path::new("/home/me/.local/bin/xenia360");
        let mut root = Kv::Obj(vec![("shortcuts".into(), Kv::Obj(Vec::new()))]);
        upsert(&mut root, shortcut_entry(exe, None)).unwrap();
        let appid = our_appid(&root).unwrap();
        assert_eq!(appid, shortcut_appid("\"/home/me/.local/bin/xenia360\"", APP_NAME) as u32);
        assert!(appid >= 0x8000_0000);

        // The user already chose a hero image.
        fs::create_dir_all(&grid).unwrap();
        fs::write(grid.join(format!("{appid}_hero.png")), b"mine").unwrap();
        assert!(!has_artwork(account.path(), appid));
        assert_eq!(write_artwork(account.path(), appid).unwrap(), 4, "portrait, banner, logo, logo position");
        assert!(has_artwork(account.path(), appid));
        for name in [format!("{appid}p.jpg"), format!("{appid}.jpg"), format!("{appid}_logo.png"), format!("{appid}.json")] {
            assert!(grid.join(&name).is_file(), "{name}");
        }
        assert!(!grid.join(format!("{appid}_hero.jpg")).exists());
        assert_eq!(write_artwork(account.path(), appid).unwrap(), 0, "nothing twice");
        let position: serde_json::Value = serde_json::from_str(LOGO_POSITION).unwrap();
        assert_eq!(position["logoPosition"]["pinnedPosition"], "BottomLeft");
        // The portrait the user swapped in survives removal; ours don't.
        fs::write(grid.join(format!("{appid}p.jpg")), b"also mine").unwrap();
        remove_artwork(account.path(), appid);
        let left: Vec<String> = fs::read_dir(&grid).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let mut left = left;
        left.sort();
        assert_eq!(left, [format!("{appid}_hero.png"), format!("{appid}p.jpg")]);
    }

    #[test]
    fn crc_and_appid_match_steam_rom_manager() {
        // SRM test: crc32("123456789") = 0xCBF43926 → shortcut id -873187034.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(shortcut_appid("", "123456789"), -873_187_034);
        assert_eq!(shortcut_appid("1234", "56789"), -873_187_034);
        assert!(shortcut_appid("\"/usr/bin/x\"", "X") < 0, "high bit always set");
    }

    #[test]
    fn round_trips_and_edits_keep_other_shortcuts() {
        // A file as Steam writes it: one game with Steam's casing.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"\x00shortcuts\x00\x000\x00");
        bytes.extend_from_slice(b"\x02appid\x00\x01\x02\x03\x84");
        bytes.extend_from_slice(b"\x01AppName\x00Other\x00\x01Exe\x00\"/opt/other\"\x00");
        bytes.extend_from_slice(b"\x00tags\x00\x010\x00fav\x00\x08");
        bytes.extend_from_slice(b"\x08\x08\x08");
        let mut root = parse(&bytes).unwrap();
        assert_eq!(write(&root), bytes, "lossless");
        assert!(our_appid(&root).is_none());

        let exe = Path::new("/home/u/.local/bin/xenia360");
        assert!(!upsert(&mut root, shortcut_entry(exe, None)).unwrap());
        assert!(our_appid(&root).is_some());
        assert!(upsert(&mut root, shortcut_entry(Path::new("/new/xenia360"), None)).unwrap(), "replaced, not duplicated");
        let reparsed = parse(&write(&root)).unwrap();
        let Some(Kv::Obj(list)) = reparsed.get("shortcuts") else { panic!() };
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].0, "1");
        assert_eq!(list[1].1.str_field("exe"), Some("\"/new/xenia360\""));
        assert_eq!(list[1].1.str_field("StartDir"), Some("\"/new\""));
        assert_eq!(
            list[1].1.get("appid"),
            Some(&Kv::Int(shortcut_appid("\"/new/xenia360\"", APP_NAME)))
        );

        assert!(remove(&mut root).unwrap());
        assert_eq!(write(&root), bytes, "back to the original");
        // Unknown field types are refused rather than rewritten.
        assert!(parse(b"\x00shortcuts\x00\x07x\x00\x08\x08").is_err());
        assert!(parse(b"\x00shortcuts\x00").is_err());
    }

    #[test]
    fn picks_the_most_recent_login() {
        let text = r#""users"
{
	"76561197960265729"
	{
		"AccountName"		"a"
		"MostRecent"		"0"
	}
	"76561197960278073"
	{
		"AccountName"		"b"
		"MostRecent"		"1"
	}
}"#;
        assert_eq!(most_recent_account(text), Some(12_345));
        assert_eq!(most_recent_account("\"users\"\n{\n}\n"), None);
    }

    #[test]
    fn edit_file_creates_backs_up_and_refuses_bad_files() {
        let dir = std::env::temp_dir().join(format!("xenia360-steam-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("config/shortcuts.vdf");
        let entry = || shortcut_entry(Path::new("/x/xenia360"), None);
        assert!(!edit_file(&file, |r| upsert(r, entry())).unwrap());
        assert!(our_appid(&parse(&fs::read(&file).unwrap()).unwrap()).is_some());
        assert!(!file.with_extension("vdf.xenia360-backup").exists(), "nothing to back up yet");
        assert!(edit_file(&file, remove).unwrap());
        assert!(file.with_extension("vdf.xenia360-backup").exists());
        fs::write(&file, b"garbage").unwrap();
        assert!(edit_file(&file, |r| upsert(r, entry())).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"garbage", "left alone");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_shortcut_starts_xenia360_with_that_game() {
        let exe = Path::new("/opt/xenia360/Xenia360.AppImage");
        let game = Path::new("/games/Halo 3's disc.iso");
        let plain = Spec::game("Halo 3", exe, None, game, None);
        assert_eq!(plain.launch_options, "--launch '/games/Halo 3'\\''s disc.iso'");
        let armada = Spec::game("Halo 3", exe, None, game, Some("/usr/libexec/armada/armada-game-launch"));
        assert!(armada.launch_options.starts_with("/usr/libexec/armada/armada-game-launch %command% --launch '"));
        // Another game, or Xenia360 itself, is a different shortcut.
        let other = Spec::game("Halo 3", exe, None, Path::new("/games/other.iso"), None);
        assert_ne!(plain.appid() as u32, 0);
        assert!(!same_shortcut(&plain.entry(), &other.entry()) || plain.appid() == other.appid());
        let dash = Spec::dashboard(exe, None);
        assert!(is_ours(&dash.entry()));
        assert!(!is_ours(&plain.entry()), "a game named like the app isn't the dashboard");
        assert!(!same_shortcut(&dash.entry(), &plain.entry()));
    }

    #[test]
    fn games_and_the_dashboard_share_the_list_without_touching_each_other() {
        let exe = Path::new("/x/xenia360");
        let mut root = Kv::Obj(vec![("shortcuts".into(), Kv::Obj(Vec::new()))]);
        let halo = Spec::game("Halo 3", exe, None, Path::new("/g/halo.iso"), None);
        let gears = Spec::game("Gears", exe, None, Path::new("/g/gears.iso"), None);
        assert!(!upsert(&mut root, shortcut_entry(exe, None)).unwrap());
        assert!(!upsert(&mut root, halo.entry()).unwrap());
        assert!(!upsert(&mut root, gears.entry()).unwrap());
        assert!(upsert(&mut root, halo.entry()).unwrap(), "same game again is a replace");
        let Some(Kv::Obj(list)) = root.get("shortcuts") else { panic!() };
        assert_eq!(list.len(), 3);

        // The game's executable moved: found by what it launches.
        let moved = Spec::game("Halo 3", Path::new("/new/xenia360"), None, Path::new("/g/halo.iso"), None);
        assert!(upsert(&mut root, moved.entry()).unwrap());
        let Some(Kv::Obj(list)) = root.get("shortcuts") else { panic!() };
        assert_eq!(list.len(), 3);

        assert!(remove_matching(&mut root, &moved.entry()).unwrap());
        assert!(our_appid(&root).is_some(), "the dashboard stays");
        assert!(!remove_matching(&mut root, &halo.entry()).unwrap());
        assert!(remove(&mut root).unwrap());
        let Some(Kv::Obj(list)) = root.get("shortcuts") else { panic!() };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].0, "0");
        assert_eq!(list[0].1.str_field("appname"), Some("Gears"));
    }

    #[test]
    fn game_artwork_uses_the_games_own_images_and_keeps_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let (cover, back) = (dir.path().join("cover.jpg"), dir.path().join("back.png"));
        fs::write(&cover, b"cover").unwrap();
        image::RgbImage::new(1280, 720).save(&back).unwrap();
        let art = Artwork::game(Some(&cover), Some(&back));
        // The wide capsule is cut from the background at Steam's size.
        let banner = art.banner.as_ref().expect("a wide capsule");
        assert_eq!(banner.ext, "jpg");
        let cut = image::load_from_memory(&banner.data).unwrap();
        assert_eq!((cut.width(), cut.height()), CAPSULE);
        assert_eq!(art, Artwork::game(Some(&cover), Some(&back)), "the same bytes every time");
        assert!(Artwork::game(Some(&cover), None).banner.is_none(), "no background, no capsule");
        assert!(Artwork::game(Some(&dir.path().join("c.gif")), None).portrait.is_none(), "kinds Steam can't take");

        let account = dir.path().join("acct");
        let id = 0x8123_4567;
        fs::create_dir_all(grid_dir(&account)).unwrap();
        fs::write(grid_dir(&account).join(format!("{id}_hero.webp")), b"mine").unwrap();
        assert_eq!(write_art(&account, id, &art).unwrap(), 2, "portrait and wide capsule: no logo, hero is the user's");
        assert!(!grid_dir(&account).join(format!("{id}.json")).exists());
        assert!(grid_dir(&account).join(format!("{id}.jpg")).is_file(), "the wide capsule is <appid>.jpg");
        assert_eq!(fs::read(grid_dir(&account).join(format!("{id}p.jpg"))).unwrap(), b"cover");
        remove_art(&account, id, &art);
        assert!(!grid_dir(&account).join(format!("{id}p.jpg")).exists());
        assert!(grid_dir(&account).join(format!("{id}_hero.webp")).exists());
    }

    #[test]
    fn the_file_is_used_whenever_steam_is_closed() {
        let called = std::cell::Cell::new(false);
        let closed = decide(false, || {
            called.set(true);
            Some("ws://x".into())
        });
        assert_eq!(closed, Mode::File);
        assert!(!called.get(), "no need to look for the debugging endpoint");
        assert_eq!(decide(true, || Some("ws://x".into())), Mode::Live("ws://x".into()));
        assert_eq!(decide(true, || None), Mode::NeedsDebugging);
    }

    #[test]
    fn the_registry_remembers_live_adds_and_defers_to_the_file_when_steam_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("steam-shortcuts.json");
        assert_eq!(Registry::load_from(&file), Registry::default(), "none yet");
        let exe = Path::new("/x/xenia360");
        let halo = Spec::game("Halo 3", exe, None, Path::new("/g/halo.iso"), None);
        let gears = Spec::game("Gears", exe, None, Path::new("/g/gears.iso"), None);
        let mut registry = Registry::default();
        registry.insert("/g/halo.iso", 4_000_000_001, &halo.launch_options);
        registry.insert("/g/gears.iso", 4_000_000_002, &gears.launch_options);
        registry.insert(DASHBOARD_KEY, 4_000_000_003, "");
        registry.save_to(&file).unwrap();
        let registry = Registry::load_from(&file);
        assert_eq!(registry.appid("/g/halo.iso"), Some(4_000_000_001));

        // Steam running: what was added is what is in Steam (not the dashboard).
        assert_eq!(registry.games(None).len(), 2);
        // Steam closed: only what its file still lists.
        let mut root = Kv::Obj(vec![("shortcuts".into(), Kv::Obj(Vec::new()))]);
        upsert(&mut root, halo.entry()).unwrap();
        let in_file = registry.games(Some(&root));
        assert_eq!(in_file.into_iter().collect::<Vec<_>>(), ["/g/halo.iso"]);

        let mut registry = registry;
        registry.remove("/g/halo.iso");
        assert_eq!(registry.appid("/g/halo.iso"), None);
        std::fs::write(&file, b"not json").unwrap();
        assert_eq!(Registry::load_from(&file), Registry::default(), "a damaged file is no registry");
    }
}
