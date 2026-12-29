use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const METRICS: [(&str, &str); 6] = [
    ("psnr", "psnr"),
    ("apsnr", "apsnr"),
    ("psnrhvs", "psnr_hvs"),
    ("ssim", "ssim"),
    ("msssim", "msssim"),
    ("ciede2000", "ciede2000"),
];

fn temp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 64x64 clip with one frame for each offset, which is added to every sample.
fn write_clip(path: &Path, colorspace: &str, offsets: &[u8]) {
    let mut data = format!("YUV4MPEG2 W64 H64 F25:1 Ip A1:1 C{colorspace}\n").into_bytes();
    for offset in offsets {
        data.extend_from_slice(b"FRAME\n");
        for i in 0..64 * 64 * 3 / 2 {
            data.push(64 + offset + (i % 16) as u8);
            if colorspace == "420p10" {
                data.push(1);
            }
        }
    }
    fs::write(path, data).unwrap();
}

/// Compares two clips where only the second frame differs.
fn run_clips(dir: &Path, args: &[&str]) {
    write_clip(&dir.join("base.y4m"), "420jpeg", &[0, 0]);
    write_clip(&dir.join("other.y4m"), "420jpeg", &[0, 8]);
    run(dir, "base.y4m", "other.y4m", args);
}

fn run(dir: &Path, base: &str, other: &str, args: &[&str]) {
    let status = Command::new(env!("CARGO_BIN_EXE_av-metrics-tool"))
        .current_dir(dir)
        .args([base, other])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
}

fn read_comparison(path: PathBuf) -> Value {
    let report: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    report["comparisons"][0].clone()
}

#[test]
fn default_output_has_no_frames() {
    let dir = temp_dir("default");
    run_clips(
        &dir,
        &[
            "--export-json=out.json",
            "--export-csv=out.csv",
            "--export-markdown=out.md",
            "--export-file=out.txt",
        ],
    );

    assert!(read_comparison(dir.join("out.json"))
        .get("frames")
        .is_none());

    let csv = fs::read_to_string(dir.join("out.csv")).unwrap();
    let lines: Vec<_> = csv.lines().collect();
    assert_eq!(
        lines[0],
        "filename,psnr,apsnr,psnr_hvs,ssim,msssim,ciede2000"
    );
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1].split(',').count(), 7);

    let markdown = fs::read_to_string(dir.join("out.md")).unwrap();
    assert!(markdown.starts_with(
        "|filename|psnr|apsnr|psnr_hvs|ssim|msssim|ciede2000|\n|-|-|-|-|-|-|-|\n|other.y4m|"
    ));
    assert_eq!(markdown.lines().count(), 3);

    let text = fs::read_to_string(dir.join("out.txt")).unwrap();
    assert!(!text.contains("Frame"));
}

#[test]
fn per_frame_json() {
    let dir = temp_dir("json");
    run_clips(&dir, &["--export-json=default.json"]);
    run_clips(&dir, &["--per-frame", "--export-json=out.json"]);

    let mut result = read_comparison(dir.join("out.json"));
    let frames = result.as_object_mut().unwrap().remove("frames").unwrap();
    assert_eq!(result, read_comparison(dir.join("default.json")));

    let frames = frames.as_array().unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["frame"], 0);
    assert_eq!(frames[1]["frame"], 1);
    assert_eq!(frames[0]["psnr"]["y"], 100.0);
    let changed = frames[1]["psnr"]["y"].as_f64().unwrap();
    // Every sample in the frame is off by 8.
    assert!((changed - 20.0 * (255.0f64 / 8.0).log10()).abs() < 1e-9);
    let apsnr = result["apsnr"]["y"].as_f64().unwrap();
    assert!((apsnr - (100.0 + changed) / 2.0).abs() < 1e-9);
}

#[test]
fn per_frame_tables_and_text() {
    let dir = temp_dir("tables");
    run_clips(
        &dir,
        &[
            "--per-frame",
            "--export-csv=out.csv",
            "--export-markdown=out.md",
            "--export-file=out.txt",
        ],
    );

    let csv = fs::read_to_string(dir.join("out.csv")).unwrap();
    let rows: Vec<Vec<_>> = csv.lines().map(|line| line.split(',').collect()).collect();
    assert!(rows.iter().all(|row| row.len() == 8));
    let frame_column: Vec<_> = rows.iter().map(|row| row[1]).collect();
    assert_eq!(frame_column, ["frame", "", "0", "1"]);

    let markdown = fs::read_to_string(dir.join("out.md")).unwrap();
    assert_eq!(markdown.lines().count(), 5);
    assert!(markdown.lines().all(|line| line.matches('|').count() == 9));

    let text = fs::read_to_string(dir.join("out.txt")).unwrap();
    assert!(text.contains("Frame 0:"));
    assert!(text.contains("Frame 1:"));
    assert_eq!(text.matches("CIEDE2000").count(), 3);
}

#[test]
fn per_frame_single_metric() {
    let dir = temp_dir("metric");
    for (arg, key) in METRICS {
        run_clips(
            &dir,
            &["--per-frame", "--metric", arg, "--export-json=out.json"],
        );
        let result = read_comparison(dir.join("out.json"));
        let frames = result["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2, "{arg}");
        for frame in frames {
            let keys: Vec<_> = frame.as_object().unwrap().keys().collect();
            assert_eq!(keys.len(), 2, "{arg}: {keys:?}");
            assert!(frame.get(key).is_some(), "{arg}: {keys:?}");
        }
    }
}

#[test]
fn single_frame_matches_overall_result() {
    let dir = temp_dir("single");
    for colorspace in ["420jpeg", "420p10"] {
        write_clip(&dir.join("base.y4m"), colorspace, &[0]);
        write_clip(&dir.join("other.y4m"), colorspace, &[8]);
        run(
            &dir,
            "base.y4m",
            "other.y4m",
            &["--per-frame", "--export-json=out.json"],
        );
        let result = read_comparison(dir.join("out.json"));
        assert_eq!(result["frames"].as_array().unwrap().len(), 1);
        for (_, key) in METRICS {
            assert!(result[key].is_object() || result[key].is_f64());
            assert_eq!(result["frames"][0][key], result[key], "{colorspace} {key}");
        }
    }
}

fn write_sized_clip(path: &Path, width: usize, height: usize, offsets: &[u8]) {
    let mut data = format!("YUV4MPEG2 W{width} H{height} F25:1 Ip A1:1 C420jpeg\n").into_bytes();
    for offset in offsets {
        data.extend_from_slice(b"FRAME\n");
        for i in 0..width * height * 3 / 2 {
            data.push(64 + offset + (i % 16) as u8);
        }
    }
    fs::write(path, data).unwrap();
}

#[test]
fn mismatched_inputs_have_no_frames() {
    let dir = temp_dir("mismatch");
    write_clip(&dir.join("base.y4m"), "420jpeg", &[0]);
    write_clip(&dir.join("other.y4m"), "420p10", &[0]);
    run(
        &dir,
        "base.y4m",
        "other.y4m",
        &["--per-frame", "--export-json=out.json"],
    );
    let result = read_comparison(dir.join("out.json"));
    assert_eq!(result["frames"].as_array().unwrap().len(), 0);

    write_sized_clip(&dir.join("smaller.y4m"), 32, 64, &[0]);
    run(
        &dir,
        "base.y4m",
        "smaller.y4m",
        &["--per-frame", "--export-json=res.json"],
    );
    let res = read_comparison(dir.join("res.json"));
    assert_eq!(res["frames"].as_array().unwrap().len(), 0);
}

#[test]
fn unequal_lengths_and_multiple_comparisons() {
    let dir = temp_dir("multi");
    write_clip(&dir.join("base.y4m"), "420jpeg", &[0, 0]);
    write_clip(&dir.join("short.y4m"), "420jpeg", &[4]);
    write_clip(&dir.join("same.y4m"), "420jpeg", &[0, 8]);
    let status = Command::new(env!("CARGO_BIN_EXE_av-metrics-tool"))
        .current_dir(&dir)
        .args([
            "base.y4m",
            "short.y4m",
            "same.y4m",
            "--per-frame",
            "--export-json=out.json",
            "--export-csv=out.csv",
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let report: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("out.json")).unwrap()).unwrap();
    let comparisons = report["comparisons"].as_array().unwrap();
    assert_eq!(comparisons.len(), 2);
    assert_eq!(comparisons[0]["frames"].as_array().unwrap().len(), 1);
    assert_eq!(comparisons[1]["frames"].as_array().unwrap().len(), 2);

    let csv = fs::read_to_string(dir.join("out.csv")).unwrap();
    let lines: Vec<_> = csv.lines().collect();
    // header + (overall + 1 frame) + (overall + 2 frames) = 6 lines
    assert_eq!(lines.len(), 6);
    assert!(lines.iter().all(|l| l.split(',').count() == 8));
}
