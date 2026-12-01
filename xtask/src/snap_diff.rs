//! `cargo xtask snap-diff`: renders every headless scene with this worktree's build and with a
//! base revision's (`origin/main` by default), and reports the scenes whose pixels differ, with
//! a diff image for each. Headless only: no window, nothing on the user's screen. The base is
//! built in its own worktree, `.sandbox/base`, kept between runs. See docs/agents/isolation.md.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, RwLock};

use crate::{Failure, Result, root, run, step};

const USAGE: &str = "cargo xtask snap-diff [--base REV] [--scene NAME]… [--theme light|dark] [--size WxH]";

pub fn main(args: &[String]) -> Result<()> {
    let mut base = "origin/main".to_string();
    let mut scenes: Vec<String> = Vec::new();
    let mut themes = vec!["light", "dark"];
    let mut size: Option<String> = None;
    let mut args = args.iter();
    let value = |name: &str, args: &mut std::slice::Iter<String>| args.next().cloned().ok_or_else(|| Failure(format!("{name} needs a value.\nusage: {USAGE}")));
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" => base = value("--base", &mut args)?,
            "--scene" => scenes.push(value("--scene", &mut args)?),
            "--theme" => match value("--theme", &mut args)?.as_str() {
                "light" => themes = vec!["light"],
                "dark" => themes = vec!["dark"],
                other => return Err(Failure(format!("unknown theme \"{other}\": light or dark."))),
            },
            "--size" => size = Some(value("--size", &mut args)?),
            other => return Err(Failure(format!("unexpected argument \"{other}\".\nusage: {USAGE}"))),
        }
    }

    let root = root();
    let sandbox = root.join(".sandbox");
    let base_tree = sandbox.join("base");
    let sha = String::from_utf8_lossy(&run("git", &["-C", &root.to_string_lossy(), "rev-parse", "--verify", &format!("{base}^{{commit}}")])?.stdout).trim().to_string();

    step("Building this worktree (cargo build -p greffier)");
    let head_bin = build(&root)?;
    step(&format!("Building {base} ({}) in {}", &sha[..sha.len().min(10)], base_tree.display()));
    checkout(&root, &base_tree, &sha)?;
    let base_bin = build(&base_tree)?;

    let head_scenes = list_scenes(&head_bin)?;
    let base_scenes = list_scenes(&base_bin)?;
    let mut all: Vec<String> = head_scenes.iter().chain(&base_scenes).cloned().collect();
    all.sort();
    all.dedup();
    if !scenes.is_empty() {
        if let Some(unknown) = scenes.iter().find(|s| !all.contains(s)) {
            return Err(Failure(format!("unknown scene \"{unknown}\" (see target/debug/greffier --list-scenes).")));
        }
        all.retain(|s| scenes.contains(s));
    }

    let out = sandbox.join("snap-diff");
    if out.exists() {
        std::fs::remove_dir_all(&out)?;
    }
    std::fs::create_dir_all(&out)?;
    step(&format!("Rendering {} scenes × {} theme(s), twice", all.len(), themes.len()));
    let jobs: Vec<(String, &str)> = all.iter().flat_map(|s| themes.iter().map(move |t| (s.clone(), *t))).collect();
    let queue = Mutex::new(jobs.iter());
    let results = Mutex::new(Vec::new());
    // Scenes that play a video or read files load them on real threads: under load their frame can
    // vary. A pair that differs is rendered again with nothing else running before it counts.
    let quiet = RwLock::new(());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some((scene, theme)) = { queue.lock().unwrap().next() } {
                    let diff = out.join(format!("{scene}.{theme}.diff.png"));
                    let pair = || {
                        let _ = std::fs::remove_file(&diff);
                        let render = |bin: &Path, scenes: &[String], side: &str| -> Option<std::result::Result<PathBuf, String>> {
                            if !scenes.contains(scene) {
                                return None;
                            }
                            let png = out.join(format!("{scene}.{theme}.{side}.png"));
                            Some(snap(bin, scene, theme, size.as_deref(), &png).map(|()| png))
                        };
                        compare_sides(render(&base_bin, &base_scenes, "base"), render(&head_bin, &head_scenes, "head"), &diff)
                    };
                    let mut verdict = {
                        let _shared = quiet.read().unwrap();
                        pair()
                    };
                    if matches!(verdict, Verdict::Differs(..)) {
                        let _alone = quiet.write().unwrap();
                        verdict = pair();
                    }
                    results.lock().unwrap().push((scene.clone(), theme, verdict));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));

    let mut changed = 0;
    for (scene, theme, verdict) in &results {
        if !matches!(verdict, Verdict::Same) {
            changed += 1;
        }
        println!("  {:<28} {:<6} {}", scene, theme, verdict.describe());
    }
    println!();
    println!("{changed} of {} renders differ from {base}. Images: {}", results.len(), out.display());
    Ok(())
}

/// Builds the app in `tree` (debug) and returns its binary.
fn build(tree: &Path) -> Result<PathBuf> {
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())).args(["build", "-p", "greffier"]).current_dir(tree).status()?;
    if !status.success() {
        return Err(Failure(format!("cargo build failed in {}.", tree.display())));
    }
    Ok(tree.join("target/debug/greffier"))
}

/// Puts the base worktree on `sha`, creating it the first time.
fn checkout(root: &Path, tree: &Path, sha: &str) -> Result<()> {
    let root = root.to_string_lossy();
    let path = tree.to_string_lossy();
    if tree.join(".git").exists() {
        run("git", &["-C", &path, "checkout", "--quiet", "--detach", "--force", sha])?;
    } else {
        let _ = run("git", &["-C", &root, "worktree", "prune"]);
        run("git", &["-C", &root, "worktree", "add", "--quiet", "--detach", &path, sha])?;
    }
    Ok(())
}

fn list_scenes(bin: &Path) -> Result<Vec<String>> {
    let output = run(bin, &["--list-scenes"])?;
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect())
}

fn snap(bin: &Path, scene: &str, theme: &str, size: Option<&str>, png: &Path) -> std::result::Result<(), String> {
    let mut command = Command::new(bin);
    command.args(["--snap", &png.to_string_lossy(), "--scene", scene, "--theme", theme]);
    if let Some(size) = size {
        command.args(["--size", size]);
    }
    let output = command.output().map_err(|e| e.to_string())?;
    if output.status.success() && png.is_file() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).lines().last().unwrap_or("no image").to_string()) }
}

/// What a scene looks like on the base and on this worktree.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Same,
    /// So many pixels differ (diff image written).
    Differs(usize, usize),
    Resized((u32, u32), (u32, u32)),
    OnlyInBase,
    OnlyInHead,
    Failed(String),
}

impl Verdict {
    fn describe(&self) -> String {
        match self {
            Verdict::Same => "same".into(),
            Verdict::Differs(n, total) => format!("DIFFERS: {n} pixels ({:.2} %)", *n as f64 * 100.0 / *total as f64),
            Verdict::Resized(a, b) => format!("RESIZED: {}×{} → {}×{}", a.0, a.1, b.0, b.1),
            Verdict::OnlyInBase => "REMOVED: only in the base".into(),
            Verdict::OnlyInHead => "NEW: only in this worktree".into(),
            Verdict::Failed(e) => format!("FAILED: {e}"),
        }
    }
}

fn compare_sides(base: Option<std::result::Result<PathBuf, String>>, head: Option<std::result::Result<PathBuf, String>>, diff: &Path) -> Verdict {
    match (base, head) {
        (Some(Err(e)), _) => Verdict::Failed(format!("base: {e}")),
        (_, Some(Err(e))) => Verdict::Failed(format!("head: {e}")),
        (None, _) => Verdict::OnlyInHead,
        (_, None) => Verdict::OnlyInBase,
        (Some(Ok(a)), Some(Ok(b))) => match (read_rgba(&a), read_rgba(&b)) {
            (Ok(a_img), Ok(b_img)) => {
                let verdict = compare(&a_img, &b_img, diff);
                if verdict == Verdict::Same {
                    let _ = std::fs::remove_file(&a);
                    let _ = std::fs::remove_file(&b);
                }
                verdict
            }
            (Err(e), _) | (_, Err(e)) => Verdict::Failed(e),
        },
    }
}

/// An RGBA image: width, height, pixels.
pub type Image = (u32, u32, Vec<u8>);

fn read_rgba(path: &Path) -> std::result::Result<Image, String> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path).map_err(|e| e.to_string())?));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("indexed PNG after expansion".into()),
    };
    Ok((info.width, info.height, rgba))
}

/// Compares two images; when they differ, writes `diff`: the new image dimmed, the differing
/// pixels in red.
pub fn compare(base: &Image, head: &Image, diff: &Path) -> Verdict {
    if (base.0, base.1) != (head.0, head.1) {
        return Verdict::Resized((base.0, base.1), (head.0, head.1));
    }
    let mut image = Vec::with_capacity(head.2.len());
    let mut differing = 0;
    for (a, b) in base.2.chunks(4).zip(head.2.chunks(4)) {
        if a == b {
            image.extend([b[0] / 3 + 170, b[1] / 3 + 170, b[2] / 3 + 170, 255]);
        } else {
            differing += 1;
            image.extend([255, 0, 0, 255]);
        }
    }
    if differing == 0 {
        return Verdict::Same;
    }
    if let Err(e) = write_rgba(diff, head.0, head.1, &image) {
        return Verdict::Failed(format!("diff image: {e}"));
    }
    Verdict::Differs(differing, (head.0 * head.1) as usize)
}

fn write_rgba(path: &Path, width: u32, height: u32, data: &[u8]) -> std::result::Result<(), String> {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(path).map_err(|e| e.to_string())?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(data).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(pixels: &[[u8; 4]]) -> Image {
        (pixels.len() as u32, 1, pixels.concat())
    }

    #[test]
    fn identical_images_are_the_same_and_write_no_diff() {
        let dir = crate::TempDir::new("greffier-snap-diff-").unwrap();
        let diff = dir.path().join("diff.png");
        let a = image(&[[1, 2, 3, 255], [4, 5, 6, 255]]);
        assert_eq!(compare(&a, &a.clone(), &diff), Verdict::Same);
        assert!(!diff.exists());
    }

    #[test]
    fn differing_pixels_are_counted_and_drawn_in_red() {
        let dir = crate::TempDir::new("greffier-snap-diff-").unwrap();
        let diff = dir.path().join("diff.png");
        let a = image(&[[1, 2, 3, 255], [4, 5, 6, 255], [7, 8, 9, 255]]);
        let b = image(&[[1, 2, 3, 255], [4, 5, 7, 255], [7, 8, 9, 255]]);
        assert_eq!(compare(&a, &b, &diff), Verdict::Differs(1, 3));
        let (w, h, pixels) = read_rgba(&diff).unwrap();
        assert_eq!((w, h), (3, 1));
        assert_eq!(&pixels[4..8], &[255, 0, 0, 255]);
        assert_ne!(&pixels[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn a_resized_render_is_reported_as_such() {
        let dir = crate::TempDir::new("greffier-snap-diff-").unwrap();
        let a = image(&[[0; 4], [0; 4]]);
        let b = image(&[[0; 4]]);
        assert_eq!(compare(&a, &b, &dir.path().join("diff.png")), Verdict::Resized((2, 1), (1, 1)));
    }
}
