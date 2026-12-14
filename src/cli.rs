//! Command-line tools that run without the dashboard window.
//!
//! `xenia360 --dump-image <game> <out> [--title-update <package|default.xexp>]`
//! writes a game's decrypted, decompressed code image (the PE the console
//! loads) to `<out>` and its XEX header to `<out>.xex`. With a title
//! update, `<out>` is the updated image Xenia runs and `<out>.xex` the
//! updated header (import table, page descriptors) that goes with it. Used by the Xenia360
//! Patch Studio to make patches; reads the game files only.

use std::path::Path;

/// `Some(exit code)` when the arguments asked for a command-line tool.
pub fn run_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--dump-image") {
        return None;
    }
    Some(match dump_image(&args[1..]) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    })
}

fn dump_image(args: &[String]) -> Result<String, String> {
    let usage = "usage: xenia360 --dump-image <game file> <output image> [--title-update <package or default.xexp>]";
    let (game, out) = match args {
        [g, o, ..] if !g.starts_with("--") && !o.starts_with("--") => (Path::new(g), Path::new(o)),
        _ => return Err(usage.into()),
    };
    let update = match &args[2..] {
        [] => None,
        [flag, path] if flag == "--title-update" => Some(Path::new(path)),
        _ => return Err(usage.into()),
    };
    let xex = crate::library::gamefile::default_xex(game)?;
    let mut image = crate::library::xex::image(&xex)?;
    let mut header = xex.clone();
    let mut note = String::from("base image");
    if let Some(update) = update {
        let raw = std::fs::read(update).map_err(|e| format!("{}: {e}", update.display()))?;
        let xexp = if raw.starts_with(b"XEX2") {
            raw
        } else {
            crate::library::gamefile::package_file(update, "default.xexp")?
        };
        (image, header) = crate::library::titleupdate::apply_with_header(&xex, &image, &xexp)?;
        note = String::from("title update applied");
    }
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(out, &image).map_err(|e| format!("{}: {e}", out.display()))?;
    let xex_out = format!("{}.xex", out.display());
    std::fs::write(&xex_out, &header).map_err(|e| format!("{xex_out}: {e}"))?;
    Ok(format!("ok: {} ({note}, {} bytes)", out.display(), image.len()))
}
