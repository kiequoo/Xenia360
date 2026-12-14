//! Game discovery from user-selected library directories.
//!
//! Verified content layouts (Xenia Canary + iso2god / Xenia Quickstart docs):
//!
//! - **Extracted**: `default.xex` or a standalone XEX.
//! - **ISO**: a `*.iso` disc image.
//! - **XBLA**: an Xbox Live Arcade content package.
//! - **GOD (Games on Demand)**: a header file (STFS/CON/LIVE magic) paired with
//!   a `<name>.data` folder of part files. Xenia opens the header file directly.
//!
//! Title IDs are read from the XEX2 execution-info header when possible:
//! extracted games via their `default.xex`, ISOs via the GDFX disc-image
//! layout (Xenia's `disc_image_device.cc`), and packages via their XContent
//! header. An 8-hex-digit file name is a fallback.

use std::fs;
use std::path::{Path, PathBuf};

use super::titleid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameFormat {
    /// Extracted folder or standalone XEX.
    Extracted,
    /// ISO disc image.
    Iso,
    /// Games-on-Demand STFS package header.
    God,
    /// Xbox Live Arcade content package.
    Xbla,
    /// Xenia's compressed disc archive (ZArchive, `.zar`).
    Zar,
}

impl GameFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            GameFormat::Extracted => "extracted",
            GameFormat::Iso => "iso",
            GameFormat::God => "god",
            GameFormat::Xbla => "xbla",
            GameFormat::Zar => "zar",
        }
    }
}

/// A game discovered on disk.
#[derive(Debug, Clone)]
pub struct FoundGame {
    /// Path handed to Xenia: the `default.xex` file, the `.iso`, or the GOD header.
    pub launch_path: PathBuf,
    pub format: GameFormat,
    /// Best-effort Title ID (from XEX header or package name).
    pub title_id: Option<String>,
    /// Folder name hint used as a fallback display title.
    pub name_hint: String,
}

/// Read enough of a file to parse its XEX2 header.
fn read_xex_header(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(path).ok()?;
    // The XEX2 header + optional headers fit comfortably in 64 KiB.
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0;
    // Read as much as available, up to the cap.
    loop {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => {
                got += n;
                if got == buf.len() {
                    break;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    buf.truncate(got);
    if buf.len() >= 0x30 {
        Some(buf)
    } else {
        None
    }
}

/// Read Xenia's XContentHeader (0x344 bytes) and the fixed prefix of
/// XContentMetadata, through xex2_opt_execution_info.title_id.
fn package_info(path: &Path) -> Option<(GameFormat, Option<String>)> {
    use std::io::Read;
    const CONTENT_TYPE: usize = 0x344;
    const TITLE_ID: usize = CONTENT_TYPE + 16 + 0x0C;
    let mut header = [0u8; TITLE_ID + 4];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    if !matches!(&header[..4], b"CON " | b"LIVE" | b"PIRS") {
        return None;
    }
    // XContentType from Xenia's xbox.h. DLC, profiles, and saves are not games.
    let format = match u32::from_be_bytes(header[CONTENT_TYPE..CONTENT_TYPE + 4].try_into().ok()?) {
        0x000D_0000 => GameFormat::Xbla,
        0x0000_4000 | 0x0000_7000 => GameFormat::God,
        _ => return None,
    };
    let id = u32::from_be_bytes(header[TITLE_ID..].try_into().ok()?);
    Some((format, (id != 0).then(|| titleid::format_title_id(id))))
}

fn title_id_from_name(name: &str) -> Option<String> {
    if titleid::is_title_id_name(name) {
        Some(name.to_ascii_uppercase())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// GDFX — Xbox 360 disc-image layout (Title ID extraction from *.iso)
// ---------------------------------------------------------------------------

/// GDFX game-partition magic (Xenia `DiscImageDevice::VerifyMagic`).
const GDFX_MAGIC: &[u8; 20] = b"MICROSOFT*XBOX*MEDIA";
/// Xbox 360 "XE sector" size (`kXESectorSize`).
const XE_SECTOR_SIZE: u64 = 2048;
/// Candidate game-partition offsets — Xenia's `likely_offsets` table
/// (`disc_image_device.cc`, `Verify`).
const GDFX_LIKELY_OFFSETS: [u64; 5] =
    [0x0000_0000, 0x0000_FB20, 0x0002_0600, 0x0208_0000, 0x0FD9_0000];
/// The FS-state sector inside the game partition ("sector 32").
const GDFX_FS_SECTOR: u64 = 32;
/// `kFileAttributeDirectory` (Xenia `vfs/entry.h`).
const GDFX_ATTR_DIRECTORY: u8 = 0x10;
/// Directory-tree recursion cap (protects against damaged/cyclic images).
const GDFX_MAX_DEPTH: u32 = 16;
/// Cap on the XEX image prefix handed to [`titleid::title_id_from_xex`].
const XEX_PREFIX_CAP: usize = 16 * 1024 * 1024;

/// Seek + bounded read; `None` on any I/O or bounds failure.
fn read_at(f: &mut fs::File, offset: u64, len: usize) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    if len == 0 {
        return Some(Vec::new());
    }
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// One GDFX directory entry: 14-byte header + inline name, mirroring Xenia's
/// `DiscImageDevice::ReadEntry`. `node_l`/`node_r` are child *ordinals*
/// (4-byte units within the same directory buffer; 0 = absent).
struct GdfxEntry {
    node_l: u16,
    node_r: u16,
    sector: u32,
    length: u32,
    attributes: u8,
    name: Vec<u8>,
}

fn read_gdfx_entry(f: &mut fs::File, buf_abs: u64, ordinal: u16, size: u64) -> Option<GdfxEntry> {
    let p = buf_abs.checked_add(u64::from(ordinal).checked_mul(4)?)?;
    if p.checked_add(14)? > size {
        return None;
    }
    let hdr = read_at(f, p, 14)?;
    let node_l = u16::from_le_bytes(hdr[0..2].try_into().ok()?);
    let node_r = u16::from_le_bytes(hdr[2..4].try_into().ok()?);
    let sector = u32::from_le_bytes(hdr[4..8].try_into().ok()?);
    let length = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
    let attributes = hdr[12];
    let name_len = usize::from(hdr[13]);
    if p.checked_add(14)?.checked_add(name_len as u64)? > size {
        return None;
    }
    let name = read_at(f, p.checked_add(14)?, name_len)?;
    Some(GdfxEntry {
        node_l,
        node_r,
        sector,
        length,
        attributes,
        name,
    })
}

/// In-order tree walk (Xenia's order: left subtree, self, directory children,
/// right subtree) searching for `default.xex`; returns its extent
/// (sector, length). Depth-capped for damaged images.
fn find_default_xex(
    f: &mut fs::File,
    game_offset: u64,
    buf_abs: u64,
    ordinal: u16,
    size: u64,
    depth: u32,
) -> Option<(u32, u32)> {
    if depth > GDFX_MAX_DEPTH {
        return None;
    }
    let entry = read_gdfx_entry(f, buf_abs, ordinal, size)?;
    if entry.node_l != 0 {
        if let Some(hit) = find_default_xex(f, game_offset, buf_abs, entry.node_l, size, depth + 1) {
            return Some(hit);
        }
    }
    if entry.name.eq_ignore_ascii_case(b"default.xex") {
        return Some((entry.sector, entry.length));
    }
    if entry.attributes & GDFX_ATTR_DIRECTORY != 0 && entry.length > 0 {
        let child_abs = game_offset.checked_add(u64::from(entry.sector).checked_mul(XE_SECTOR_SIZE)?)?;
        if child_abs.checked_add(u64::from(entry.length))? <= size {
            if let Some(hit) = find_default_xex(f, game_offset, child_abs, 0, size, depth + 1) {
                return Some(hit);
            }
        }
    }
    if entry.node_r != 0 {
        if let Some(hit) = find_default_xex(f, game_offset, buf_abs, entry.node_r, size, depth + 1) {
            return Some(hit);
        }
    }
    None
}

/// Extract the Title ID from a GDFX-format Xbox 360 disc image (`*.iso`).
///
/// Layout ported 1:1 from Xenia Canary's `src/xenia/vfs/devices/disc_image_device.cc`
/// and verified live on 2026-12-09: every ISO of the dev library yielded a
/// Title ID, and the extracted IDs matched x360db (Alan Wake → 4D530805,
/// Gears of War 2 → 4D53082D, …). Non-GDFX images (magic absent) return
/// `None`; callers fall back to the filename hint. Only a handful of small
/// seeks happen per image — safe on multi-GB files.
fn title_id_from_iso(path: &Path) -> Option<String> {
    titleid::title_id_from_xex(&iso_xex_prefix(path)?).map(titleid::format_title_id)
}

/// Where an ISO's `default.xex` is: the open image, the file's absolute
/// offset and its length.
fn iso_default_xex_extent(path: &Path) -> Option<(fs::File, u64, u32)> {
    let mut f = fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();

    // 1) Locate the game partition: magic at offset + FS sector.
    let game_offset = GDFX_LIKELY_OFFSETS.iter().copied().find(|off| {
        match off.checked_add(GDFX_FS_SECTOR * XE_SECTOR_SIZE) {
            Some(at) => read_at(&mut f, at, GDFX_MAGIC.len())
                .map(|b| b.as_slice() == GDFX_MAGIC)
                .unwrap_or(false),
            None => false,
        }
    })?;

    // 2) FS state: root directory sector/size at FS_SECTOR + 20/24 (Xenia `Verify`).
    let fs_at = game_offset.checked_add(GDFX_FS_SECTOR.checked_mul(XE_SECTOR_SIZE)?)?;
    let fs = read_at(&mut f, fs_at, 32)?;
    let root_sector = u32::from_le_bytes(fs[20..24].try_into().ok()?);
    let root_size = u32::from_le_bytes(fs[24..28].try_into().ok()?);
    if root_size < 13 || root_size > 32 * 1024 * 1024 {
        return None; // Xenia: kErrorDamagedFile
    }
    let root_abs = game_offset.checked_add(u64::from(root_sector).checked_mul(XE_SECTOR_SIZE)?)?;
    if root_abs.checked_add(u64::from(root_size))? > size {
        return None;
    }

    // 3) Walk the directory tree for default.xex.
    let (sector, length) = find_default_xex(&mut f, game_offset, root_abs, 0, size, 0)?;
    let extent_abs = game_offset.checked_add(u64::from(sector).checked_mul(XE_SECTOR_SIZE)?)?;
    if extent_abs.checked_add(u64::from(length))? > size {
        return None;
    }
    Some((f, extent_abs, length))
}

/// The whole `default.xex` of a disc image (None past `cap` bytes).
pub(crate) fn iso_default_xex(path: &Path, cap: usize) -> Option<Vec<u8>> {
    let (mut f, at, length) = iso_default_xex_extent(path)?;
    if length as usize > cap {
        return None;
    }
    read_at(&mut f, at, length as usize)
}

/// The start of an ISO's `default.xex`, through its execution-info payload.
fn iso_xex_prefix(path: &Path) -> Option<Vec<u8>> {
    let (mut f, extent_abs, _) = iso_default_xex_extent(path)?;

    // 4) XEX2 header at the file extent → Title ID via the shared parser.
    let head = read_at(&mut f, extent_abs, 0x18)?;
    if &head[0..4] != b"XEX2" {
        return None;
    }
    let header_count = u32::from_be_bytes(head[0x14..0x18].try_into().ok()?) as usize;
    if header_count > 4096 {
        return None; // sanity cap
    }
    let table_bytes = header_count * 8; // ≤ 32768 — no overflow
    let table = read_at(&mut f, extent_abs.checked_add(0x18)?, table_bytes)?;
    let mut payload_off: Option<u32> = None;
    for i in 0..header_count {
        let key = u32::from_be_bytes(table[i * 8..i * 8 + 4].try_into().ok()?);
        if key == titleid::XEX_HEADER_EXECUTION_INFO {
            payload_off = Some(u32::from_be_bytes(table[i * 8 + 4..i * 8 + 8].try_into().ok()?));
            break;
        }
    }
    let payload_off = payload_off?;
    // Read the image prefix through the exec-info payload and reuse the
    // verified XEX2 parser (the header table must fit in the prefix too).
    let table_end = 0x18u32 + table_bytes as u32;
    let prefix_len = payload_off.checked_add(0x10)?.max(table_end);
    if prefix_len as usize > XEX_PREFIX_CAP {
        return None; // payload absurdly far in — not a sane default.xex
    }
    read_at(&mut f, extent_abs, prefix_len as usize)
}

/// The game's media ID (which disc release it is), as XboxUnity lists title
/// updates by it: `xex2_opt_execution_info.media_id` in an extracted
/// `default.xex` or an ISO's, or the same field of a GOD/Arcade package's
/// XContentMetadata (header offset 0x354, before the Title ID at 0x360).
pub fn media_id(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut magic = [0u8; 4];
    fs::File::open(path).ok()?.read_exact(&mut magic).ok()?;
    let id = match &magic {
        b"XEX2" => titleid::media_id_from_xex(&read_xex_header(path)?)?,
        b"CON " | b"LIVE" | b"PIRS" => {
            let mut header = [0u8; 0x358];
            fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
            u32::from_be_bytes(header[0x354..0x358].try_into().ok()?)
        }
        _ if crate::library::gamefile::is_zar(path) => {
            titleid::media_id_from_xex(&crate::library::gamefile::default_xex(path).ok()?)?
        }
        _ => titleid::media_id_from_xex(&iso_xex_prefix(path)?)?,
    };
    (id != 0).then(|| titleid::format_title_id(id))
}

/// Scan one directory entry and classify it, if it is a game.
fn classify_entry(path: &Path) -> Option<FoundGame> {
    let name = path.file_name()?.to_string_lossy().to_string();
    // Skip hidden entries.
    if name.starts_with('.') {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }

    if meta.is_dir() {
        return None; // handled by the recursive walk
    }

    let lower = name.to_ascii_lowercase();
    // Some collections name their XBLA packages `.xex`. Like Xenia, go by
    // what the file holds.
    if lower.ends_with(".xex")
        && let Some((format, title_id)) = package_info(path)
    {
        return Some(FoundGame {
            launch_path: path.to_path_buf(),
            format,
            title_id,
            name_hint: path.file_stem()?.to_string_lossy().into_owned(),
        });
    }
    if lower.ends_with(".xex") {
        let title_id = read_xex_header(path)
            .and_then(|b| titleid::title_id_from_xex(&b))
            .map(titleid::format_title_id);
        let name_hint = if lower == "default.xex" {
            path.parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone())
        } else {
            // Ignore auxiliary executables in extracted games.
            if title_id.is_none() || path.with_file_name("default.xex").is_file() {
                return None;
            }
            path.file_stem()?.to_string_lossy().into_owned()
        };
        return Some(FoundGame {
            launch_path: path.to_path_buf(),
            format: GameFormat::Extracted,
            title_id,
            name_hint,
        });
    }

    // Xenia recognises disc images by content; `.xiso` is the other common
    // name for them.
    if lower.ends_with(".iso") || lower.ends_with(".xiso") {
        // Title ID: GDFX disc-image extraction first (authoritative — read
        // from the image's own manifest), falling back to an 8-hex-digit
        // filename stem (e.g. "415308A2.iso").
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let title_id = title_id_from_iso(path).or_else(|| title_id_from_name(&stem));
        return Some(FoundGame {
            launch_path: path.to_path_buf(),
            format: GameFormat::Iso,
            title_id,
            name_hint: name.clone(),
        });
    }

    if lower.ends_with(".zar") {
        if !crate::library::gamefile::is_zar(path) {
            return None;
        }
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let title_id = crate::library::gamefile::default_xex(path)
            .ok()
            .and_then(|xex| titleid::title_id_from_xex(&xex))
            .map(titleid::format_title_id)
            .or_else(|| title_id_from_name(&stem));
        return Some(FoundGame {
            launch_path: path.to_path_buf(),
            format: GameFormat::Zar,
            title_id,
            name_hint: name.clone(),
        });
    }

    let extension = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    if extension.as_deref().is_none_or(|ext| matches!(ext, "stfs" | "con" | "live" | "pirs")) {
        let (format, title_id) = package_info(path)?;
        let stem = path.file_stem()?.to_string_lossy();
        return Some(FoundGame {
            launch_path: path.to_path_buf(),
            format,
            title_id: title_id.or_else(|| title_id_from_name(&stem)),
            name_hint: name,
        });
    }

    None
}

pub struct ScanResult {
    pub games: Vec<FoundGame>,
    /// Title updates and DLC packages found alongside the games.
    pub content: Vec<FoundContent>,
    pub complete: bool,
}

/// A title update or DLC package found in a library folder.
#[derive(Debug, Clone)]
pub struct FoundContent {
    pub path: PathBuf,
    pub info: crate::emulator::content::PackageInfo,
}

/// Package files have no extension or a package-style one (see
/// `classify_entry`).
fn content_entry(path: &Path) -> Option<FoundContent> {
    let extension = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    if !extension.as_deref().is_none_or(|ext| matches!(ext, "stfs" | "con" | "live" | "pirs")) {
        return None;
    }
    let info = crate::emulator::content::read_package(path)?;
    crate::emulator::content::is_addon(&info).then(|| FoundContent { path: path.to_path_buf(), info })
}

/// Recursively scan `root` for games, up to `max_depth` directories deep.
///
/// Runs on the caller's thread (intended for `spawn_blocking`).
pub fn scan_root(root: &Path, max_depth: usize) -> ScanResult {
    let mut out = Vec::new();
    let mut content = Vec::new();
    let mut complete = true;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("xenia360: cannot read library folder {}: {e}", dir.display());
                complete = false;
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                complete = false;
                continue;
            };
            if ft.is_dir() {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else if ft.is_file() {
                if let Some(g) = classify_entry(&path) {
                    out.push(g);
                } else if let Some(found) = content_entry(&path) {
                    content.push(found);
                }
            }
        }
    }
    // Keep the first disc of a known Title ID. Files without a Title ID are
    // independent games even when they share a directory.
    out.sort_by(|a, b| {
        (
            a.title_id.clone().unwrap_or_default(),
            a.launch_path.to_string_lossy().to_lowercase(),
        )
            .cmp(&(
                b.title_id.clone().unwrap_or_default(),
                b.launch_path.to_string_lossy().to_lowercase(),
            ))
    });
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    out.retain(|game| game.title_id.as_ref().is_none_or(|id| seen.insert(id.clone())));
    content.sort_by(|a, b| a.path.cmp(&b.path));
    ScanResult { games: out, content, complete }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_xex(path: &Path, title_id: u32) {
        // Minimal synthetic XEX2 mirroring the titleid test helper. The
        // exec-info value is the payload's offset from the *image base*
        // (Xenia `GetOptHeader`), so the absolute 0x20 goes in verbatim.
        let mut buf = vec![0u8; 0x30];
        buf[0..4].copy_from_slice(b"XEX2");
        buf[0x8..0xC].copy_from_slice(&0x28u32.to_be_bytes());
        buf[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
        buf[0x18..0x1C].copy_from_slice(&titleid::XEX_HEADER_EXECUTION_INFO.to_be_bytes());
        buf[0x1C..0x20].copy_from_slice(&0x20u32.to_be_bytes());
        buf[0x2C..0x30].copy_from_slice(&title_id.to_be_bytes());
        fs::write(path, buf).unwrap();
    }

    /// Build a synthetic GDFX image (game partition at offset 0) whose single
    /// `default.xex` extent carries `tid`. With `nested`, the file lives one
    /// directory level down (exercises the tree walk + directory flag).
    ///
    /// Sector map: 32 = FS state (magic, root sector/size), 33 = root
    /// directory buffer, 34 = child directory buffer (nested only),
    /// 35 = XEX2 extent (exec-info payload at image offset 0x40).
    fn write_gdfx_image(path: &Path, tid: u32, nested: bool) {
        let sec = |n: usize| n * 2048;
        let mut img = vec![0u8; 40 * 2048];

        img[sec(32)..sec(32) + 20].copy_from_slice(b"MICROSOFT*XBOX*MEDIA");
        img[sec(32) + 20..sec(32) + 24].copy_from_slice(&33u32.to_le_bytes());
        img[sec(32) + 24..sec(32) + 28].copy_from_slice(&64u32.to_le_bytes());

        let ex = sec(35);
        img[ex..ex + 4].copy_from_slice(b"XEX2");
        img[ex + 0x14..ex + 0x18].copy_from_slice(&1u32.to_be_bytes());
        img[ex + 0x18..ex + 0x1C].copy_from_slice(&titleid::XEX_HEADER_EXECUTION_INFO.to_be_bytes());
        img[ex + 0x1C..ex + 0x20].copy_from_slice(&0x40u32.to_be_bytes());
        img[ex + 0x4C..ex + 0x50].copy_from_slice(&tid.to_be_bytes());

        fn put_entry(
            img: &mut Vec<u8>,
            at: usize,
            sector: u32,
            length: u32,
            attrs: u8,
            name: &[u8],
        ) {
            img[at + 4..at + 8].copy_from_slice(&sector.to_le_bytes());
            img[at + 8..at + 12].copy_from_slice(&length.to_le_bytes());
            img[at + 12] = attrs;
            img[at + 13] = name.len() as u8;
            img[at + 14..at + 14 + name.len()].copy_from_slice(name);
        }

        if nested {
            put_entry(&mut img, sec(33), 34, 64, 0x10, b"GAMES");
            put_entry(&mut img, sec(34), 35, 0x100, 0x00, b"default.xex");
        } else {
            put_entry(&mut img, sec(33), 35, 0x100, 0x00, b"default.xex");
        }
        fs::write(path, img).unwrap();
    }

    #[test]
    fn finds_zarchives_and_xiso_images() {
        let dir = tempfile::tempdir().unwrap();
        let zar = dir.path().join("Some Game.zar");
        fs::write(&zar, crate::library::gamefile::tests::zar(&crate::library::titleid::tests::synthetic_xex(0x4D53_082D))).unwrap();
        let found = classify_entry(&zar).expect("zar found");
        assert_eq!(found.format, GameFormat::Zar);
        assert_eq!(found.title_id.as_deref(), Some("4D53082D"));
        // A .zar that is not a ZArchive is ignored.
        let fake = dir.path().join("fake.zar");
        fs::write(&fake, b"nope").unwrap();
        assert!(classify_entry(&fake).is_none());
        // .xiso is a disc image name too (Title ID from the file name here).
        let xiso = dir.path().join("4D530805.xiso");
        fs::write(&xiso, b"not really an image").unwrap();
        let found = classify_entry(&xiso).expect("xiso found");
        assert_eq!((found.format, found.title_id.as_deref()), (GameFormat::Iso, Some("4D530805")));
    }

    #[test]
    fn multi_disc_sets_collapse_to_one_entry() {
        let dir = std::env::temp_dir().join("xenia360_multidisc_test");
        let _ = fs::remove_dir_all(&dir);
        let d1 = dir.join("Disc 1");
        let d2 = dir.join("Disc 2");
        fs::create_dir_all(&d1).unwrap();
        fs::create_dir_all(&d2).unwrap();
        // Same Title ID in two discs: one library entry, first disc wins.
        write_gdfx_image(&d1.join("game.iso"), 0x415308A2, false);
        write_gdfx_image(&d2.join("game.iso"), 0x415308A2, false);
        let found = scan_root(&dir, 4).games;
        assert_eq!(found.len(), 1);
        assert!(found[0].launch_path.to_string_lossy().contains("Disc 1"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn finds_iso_title_id_via_gdfx() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_gdfx1");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_gdfx_image(&dir.join("game.iso"), 0x415308A2, false);

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].format, GameFormat::Iso);
        assert_eq!(found[0].title_id.as_deref(), Some("415308A2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_iso_title_id_in_subdirectory() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_gdfx2");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_gdfx_image(&dir.join("game.iso"), 0x4D530805, true);

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title_id.as_deref(), Some("4D530805"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_gdfx_iso_still_discovered_without_title_id() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_gdfx3");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("game.iso"), vec![0u8; 40 * 2048]).unwrap();

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title_id, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gdfx_wins_over_filename_hint() {
        // The image's own manifest is authoritative even when the filename
        // looks like a (different) Title ID.
        let dir = std::env::temp_dir().join("xenia360_scan_test_gdfx4");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        write_gdfx_image(&dir.join("415308A2.iso"), 0x41530999, false);

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title_id.as_deref(), Some("41530999"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filename_stem_hint_fallback_for_non_gdfx_iso() {
        // Non-GDFX image named by its Title ID stem → hint fallback.
        let dir = std::env::temp_dir().join("xenia360_scan_test_gdfx5");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("415308A2.iso"), vec![0u8; 40 * 2048]).unwrap();

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title_id.as_deref(), Some("415308A2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_extracted_game_with_title_id() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_1");
        let _ = fs::remove_dir_all(&dir);
        let game = dir.join("Halo 3");
        fs::create_dir_all(&game).unwrap();
        write_xex(&game.join("default.xex"), 0x415308A2);

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].format, GameFormat::Extracted);
        assert_eq!(found[0].title_id.as_deref(), Some("415308A2"));
        assert_eq!(found[0].name_hint, "Halo 3");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_xbla_and_god_title_ids_and_skips_dlc() {
        let dir = std::env::temp_dir().join("xenia360_scan_xcontent");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (name, kind, id) in [
            ("arcade", 0x000D_0000u32, 0x584108DAu32),
            ("ondemand", 0x0000_7000, 0x4D530805),
            ("dlc", 0x0000_0002, 0x58410000),
        ] {
            let mut header = [0u8; 0x364];
            header[..4].copy_from_slice(b"LIVE");
            header[0x344..0x348].copy_from_slice(&kind.to_be_bytes());
            header[0x360..].copy_from_slice(&id.to_be_bytes());
            fs::write(dir.join(name), header).unwrap();
        }
        let scan = scan_root(&dir, 4);
        assert_eq!(scan.games.len(), 2);
        assert_eq!(scan.games[0].format, GameFormat::God);
        assert_eq!(scan.games[0].title_id.as_deref(), Some("4D530805"));
        assert_eq!(scan.games[1].format, GameFormat::Xbla);
        assert_eq!(scan.games[1].title_id.as_deref(), Some("584108DA"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_packages_named_xex() {
        use crate::emulator::content::{self, tests::package};
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Peggle.xex"), package(b"LIVE", 0x000D_0000, 0x5841_0889, false, "Peggle")).unwrap();
        fs::write(dir.path().join("Add-on.xex"), package(b"LIVE", content::MARKETPLACE, 0x5841_0889, true, "Add-on")).unwrap();

        let games = scan_root(dir.path(), 1).games;
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].format, GameFormat::Xbla);
        assert_eq!(games[0].title_id.as_deref(), Some("58410889"));
        assert_eq!(games[0].name_hint, "Peggle");
    }

    #[test]
    fn collects_title_updates_and_dlc_beside_games() {
        use crate::emulator::content::{self, tests::package};
        let dir = std::env::temp_dir().join(format!("xenia360_scan_content_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("Gears of War 2/updates")).unwrap();
        fs::write(dir.join("Gears of War 2/game.iso"), b"not-really-an-iso").unwrap();
        fs::write(dir.join("Gears of War 2/updates/tu6"),
            package(b"LIVE", content::INSTALLER, 0x4D53_082D, true, "Title Update 6")).unwrap();
        fs::write(dir.join("Gears of War 2/updates/map.pack.txt"),
            package(b"LIVE", content::MARKETPLACE, 0x4D53_082D, true, "Ignored extension")).unwrap();
        fs::write(dir.join("Gears of War 2/updates/save"),
            package(b"CON ", 1, 0x4D53_082D, false, "A save")).unwrap();

        let scan = scan_root(&dir, 4);
        assert_eq!(scan.games.len(), 1);
        assert_eq!(scan.content.len(), 1);
        assert_eq!(scan.content[0].info.display_name, "Title Update 6");
        assert_eq!(scan.content[0].info.title_id, "4D53082D");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_iso() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_2");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("game.iso"), b"not-really-an-iso").unwrap();

        let found = scan_root(&dir, 3).games;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].format, GameFormat::Iso);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unrelated_isos_without_title_ids_share_a_folder() {
        let dir = std::env::temp_dir().join("xenia360_scan_independent_isos");
        let _ = fs::remove_dir_all(&dir);
        assert!(!scan_root(&dir, 4).complete);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Game One.iso"), []).unwrap();
        fs::write(dir.join("Game Two.iso"), []).unwrap();
        let scan = scan_root(&dir, 4);
        assert!(scan.complete);
        assert_eq!(scan.games.len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ignores_non_games() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_3");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("notes.txt"), b"hi").unwrap();
        fs::write(dir.join("sub").join(" readme.md"), b"hi").unwrap();

        let found = scan_root(&dir, 3).games;
        assert!(found.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn respects_max_depth() {
        let dir = std::env::temp_dir().join("xenia360_scan_test_4");
        let _ = fs::remove_dir_all(&dir);
        let deep = dir.join("a").join("b").join("c");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("default.xex"), b"XEX2xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx").unwrap();

        // depth 0 finds nothing at level 3; depth 4 finds it.
        assert!(scan_root(&dir, 1).games.is_empty());
        assert_eq!(scan_root(&dir, 5).games.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod media_probe {
    /// Prints the media ID of each file in `XENIA360_MEDIA_PROBE`
    /// (newline-separated paths). A manual check against real games.
    #[test]
    #[ignore]
    fn print_media_ids() {
        let paths = std::env::var("XENIA360_MEDIA_PROBE").unwrap_or_default();
        for path in paths.lines().filter(|p| !p.is_empty()) {
            println!("{:?} {path}", super::media_id(std::path::Path::new(path)));
        }
    }
}
