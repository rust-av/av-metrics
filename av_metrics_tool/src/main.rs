#![allow(clippy::upper_case_acronyms)]

use av_metrics::video::decode::{Decoder, VideoDetails};
use av_metrics::video::*;
#[cfg(feature = "ffmpeg")]
use av_metrics_decoders::FfmpegDecoder;
#[cfg(not(feature = "ffmpeg"))]
use av_metrics_decoders::Y4MDecoder;
use clap::{Arg, ArgAction, Command};
use console::style;
use indicatif::{ProgressBar, ProgressStyle};
use serde::Serialize;
use std::error::Error;
use std::fs::File;
#[cfg(not(feature = "ffmpeg"))]
use std::io::BufReader;
use std::io::{BufWriter, Stdout, Write};
use std::path::Path;

fn main() -> Result<(), String> {
    let cli = Command::new("AV Metrics")
        .version(env!("CARGO_PKG_VERSION"))
        .author(env!("CARGO_PKG_AUTHORS"))
        .about(env!("CARGO_PKG_DESCRIPTION"))
        .arg(
            Arg::new("BASE")
                .help("The base input file to compare--currently supports Y4M files")
                .required(true)
                .index(1),
        )
        .arg(
            Arg::new("FILES")
                .help("The alternate input files to compare with the base file")
                .required(true)
                .num_args(1..)
                .index(2),
        )
        .arg(
            Arg::new("METRIC")
                .help("Run only one metric, instead of the entire suite")
                .long("metric")
                .num_args(1)
                .value_parser(["psnr", "apsnr", "psnrhvs", "ssim", "msssim", "ciede2000"]),
        )
        .arg(
            Arg::new("JSON")
                .help("Output results as JSON--useful for piping to other programs")
                .long("export-json")
                .num_args(1)
                .value_name("FILE"),
        )
        .arg(
            Arg::new("CSV")
                .help("Output results as CSV")
                .long("export-csv")
                .num_args(1)
                .value_name("FILE"),
        )
        .arg(
            Arg::new("MARKDOWN")
                .help("Output results as Markdown")
                .long("export-markdown")
                .num_args(1)
                .value_name("FILE"),
        )
        .arg(
            Arg::new("FILE")
                .help("Output results to a file")
                .long("export-file")
                .num_args(1)
                .value_name("FILE"),
        )
        .arg(
            Arg::new("QUIET")
                .help("Do not output to stdout")
                .long("quiet")
                .num_args(0),
        )
        .arg(
            Arg::new("FRAMES")
                .help("Count the number of frames in a file")
                .long("frames")
                .num_args(0),
        )
        .arg(
            Arg::new("PER_FRAME")
                .help("Also output the metrics for each frame")
                .long("per-frame")
                .action(ArgAction::SetTrue),
        )
        .get_matches();
    let base = cli.get_one::<String>("BASE").unwrap();
    let inputs = cli.get_many::<String>("FILES").unwrap();
    let mut writers = vec![];
    if let Some(filename) = cli.get_one::<String>("FILE") {
        writers.push(OutputType::TEXT(BufWriter::new(
            File::create(filename).map_err(|err| err.to_string())?,
        )));
    };
    if let Some(filename) = cli.get_one::<String>("JSON") {
        writers.push(OutputType::JSON(BufWriter::new(
            File::create(filename).map_err(|err| err.to_string())?,
        )));
    };
    if let Some(filename) = cli.get_one::<String>("CSV") {
        writers.push(OutputType::CSV(BufWriter::new(
            File::create(filename).map_err(|err| err.to_string())?,
        )));
    };
    if let Some(filename) = cli.get_one::<String>("MARKDOWN") {
        writers.push(OutputType::Markdown(BufWriter::new(
            File::create(filename).map_err(|err| err.to_string())?,
        )));
    };
    if !cli.contains_id("QUIET") {
        writers.push(OutputType::Stdout(BufWriter::new(std::io::stdout())));
    }

    let base_type = InputType::detect(base);

    let metrics = cli.get_one::<String>("METRIC").map(String::as_str);

    let per_frame = cli.get_flag("PER_FRAME");

    let mut report = Report {
        base,
        ..Default::default()
    };

    for input in inputs {
        let input_type = InputType::detect(input);

        match (base_type, input_type) {
            (InputType::Video, InputType::Video) => {
                report.comparisons.push(run_video_metrics(
                    base,
                    input,
                    metrics,
                    cli.contains_id("QUIET"),
                    cli.contains_id("FRAMES"),
                    per_frame,
                ));
            }
            (InputType::Audio, InputType::Audio) => {
                return Err("No audio metrics currently implemented, exiting.".to_owned());
            }
            (InputType::Video, InputType::Audio) | (InputType::Audio, InputType::Video) => {
                return Err("Incompatible input files.".to_owned());
            }
            (InputType::Unknown, _) | (_, InputType::Unknown) => {
                return Err("Unsupported input format.".to_owned());
            }
        };
    }

    for writer in writers.iter_mut() {
        report.print(writer)?;
    }

    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum InputType {
    Video,
    #[allow(dead_code)]
    Audio,
    #[allow(dead_code)]
    Unknown,
}

impl InputType {
    pub fn detect<P: AsRef<Path>>(_filename: P) -> Self {
        // FIXME: For now, just assume anything is a video, since that's all we currently support.
        InputType::Video
    }
}

#[cfg(not(feature = "ffmpeg"))]
pub fn get_decoder<P: AsRef<Path>>(input: P) -> Result<Y4MDecoder<BufReader<File>>, String> {
    av_metrics_decoders::y4m::new_decoder_from_file(input)
}

#[cfg(feature = "ffmpeg")]
pub fn get_decoder<P: AsRef<Path>>(input: P) -> Result<FfmpegDecoder, String> {
    FfmpegDecoder::new(input.as_ref())
}

#[derive(Debug, Clone, Serialize, Default)]
struct MetricsResults {
    filename: String,
    #[serde(flatten)]
    metrics: Metrics,
    #[serde(skip_serializing_if = "Option::is_none")]
    frames: Option<Vec<FrameMetrics>>,
}

impl MetricsResults {
    /// Table rows for this file, each with its `frame` cell if per-frame output is enabled.
    /// The `frame` cell is empty for the overall result.
    fn rows(&self, per_frame: bool, separator: char) -> Vec<(String, &Metrics)> {
        if !per_frame {
            return vec![(String::new(), &self.metrics)];
        }
        std::iter::once((separator.to_string(), &self.metrics))
            .chain(
                self.frames
                    .iter()
                    .flatten()
                    .map(|f| (format!("{}{separator}", f.frame), &f.metrics)),
            )
            .collect()
    }
}

#[derive(Debug, Clone, Serialize)]
struct FrameMetrics {
    frame: usize,
    #[serde(flatten)]
    metrics: Metrics,
}

#[derive(Debug, Clone, Serialize, Default)]
struct Metrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    psnr: Option<PlanarMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apsnr: Option<PlanarMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    psnr_hvs: Option<PlanarMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ssim: Option<PlanarMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    msssim: Option<PlanarMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ciede2000: Option<f64>,
}

impl Metrics {
    fn print_text(&self, writer: &mut OutputType) -> Result<(), String> {
        Text::print_result(writer, "PSNR", self.psnr)?;
        Text::print_result(writer, "APSNR", self.apsnr)?;
        Text::print_result(writer, "PSNR HVS", self.psnr_hvs)?;
        Text::print_result(writer, "SSIM", self.ssim)?;
        Text::print_result(writer, "MSSSIM", self.msssim)?;
        Text::print_result(writer, "CIEDE2000", self.ciede2000)
    }
}

fn run_video_metrics(
    input1: &str,
    input2: &str,
    metric: Option<&str>,
    quiet: bool,
    all_frames: bool,
    per_frame: bool,
) -> MetricsResults {
    let mut results = Metrics::default();

    let (progress, total_frames) = if quiet || !console::user_attended() {
        (ProgressBar::hidden(), 0)
    } else if all_frames {
        let total_frames = total_frames(&input1, &input2);
        (
            ProgressBar::new(total_frames).with_style(
                ProgressStyle::default_spinner()
                    .template("{prefix} - Frame {pos}/{msg}")
                    .unwrap(),
            ),
            total_frames,
        )
    } else {
        (
            ProgressBar::new_spinner().with_style(
                ProgressStyle::default_spinner()
                    .template("{prefix} - Frame {pos}")
                    .unwrap(),
            ),
            0,
        )
    };

    if all_frames {
        progress.set_message(total_frames.to_string());
    }

    let progress_fn = |frameno: usize| {
        if frameno != usize::MAX {
            progress.set_position(frameno as u64);
        }
    };

    if metric.is_none() || metric == Some("psnr") {
        progress.set_prefix("Computing PSNR");
        progress.reset();
        results.psnr = Psnr::run(input1, input2, progress_fn);
    }

    if metric.is_none() || metric == Some("apsnr") {
        progress.set_prefix("Computing APSNR");
        progress.reset();
        results.apsnr = APsnr::run(input1, input2, progress_fn);
    }

    if metric.is_none() || metric == Some("psnrhvs") {
        progress.set_prefix("Computing PSNR-HVS");
        progress.reset();
        results.psnr_hvs = PsnrHvs::run(input1, input2, progress_fn);
    }

    if metric.is_none() || metric == Some("ssim") {
        progress.set_prefix("Computing SSIM");
        progress.reset();
        results.ssim = Ssim::run(input1, input2, progress_fn);
    }

    if metric.is_none() || metric == Some("msssim") {
        progress.set_prefix("Computing MSSSIM");
        progress.reset();
        results.msssim = MsSsim::run(input1, input2, progress_fn);
    }

    if metric.is_none() || metric == Some("ciede2000") {
        progress.set_prefix("Computing CIEDE2000");
        progress.reset();
        results.ciede2000 = Ciede2000::run(input1, input2, progress_fn);
    }

    let frames = per_frame.then(|| {
        progress.set_prefix("Computing per-frame metrics");
        progress.reset();
        run_frame_metrics(input1, input2, metric, progress_fn)
    });

    MetricsResults {
        filename: input2.to_owned(),
        metrics: results,
        frames,
    }
}

fn run_frame_metrics<F: Fn(usize)>(
    input1: &str,
    input2: &str,
    metric: Option<&str>,
    progress_callback: F,
) -> Vec<FrameMetrics> {
    let mut dec1 = get_decoder(input1).expect("Failed to open input file 1");
    let mut dec2 = get_decoder(input2).expect("Failed to open input file 2");
    let details1 = dec1.get_video_details();
    let details2 = dec2.get_video_details();
    if details1.width != details2.width
        || details1.height != details2.height
        || details1.bit_depth != details2.bit_depth
        || details1.chroma_sampling != details2.chroma_sampling
    {
        return Vec::new();
    }
    if details1.bit_depth > 8 {
        calculate_frame_metrics::<_, u16, _>(&mut dec1, &mut dec2, metric, progress_callback)
    } else {
        calculate_frame_metrics::<_, u8, _>(&mut dec1, &mut dec2, metric, progress_callback)
    }
}

fn calculate_frame_metrics<D: Decoder, P: Pixel, F: Fn(usize)>(
    dec1: &mut D,
    dec2: &mut D,
    metric: Option<&str>,
    progress_callback: F,
) -> Vec<FrameMetrics> {
    let VideoDetails {
        bit_depth,
        chroma_sampling: cs,
        ..
    } = dec1.get_video_details();
    let mut frames = Vec::new();

    while let (Some(f1), Some(f2)) = (dec1.read_video_frame::<P>(), dec2.read_video_frame::<P>()) {
        let mut results = Metrics::default();
        if metric.is_none() || metric == Some("psnr") {
            results.psnr = psnr::calculate_frame_psnr(&f1, &f2, bit_depth, cs).ok();
        }
        if metric.is_none() {
            // APSNR is the mean of the per-frame PSNRs, so they are equal for one frame.
            results.apsnr = results.psnr;
        } else if metric == Some("apsnr") {
            results.apsnr = psnr::calculate_frame_psnr(&f1, &f2, bit_depth, cs).ok();
        }
        if metric.is_none() || metric == Some("psnrhvs") {
            results.psnr_hvs = psnr_hvs::calculate_frame_psnr_hvs(&f1, &f2, bit_depth, cs).ok();
        }
        if metric.is_none() || metric == Some("ssim") {
            results.ssim = ssim::calculate_frame_ssim(&f1, &f2, bit_depth, cs).ok();
        }
        if metric.is_none() || metric == Some("msssim") {
            results.msssim = ssim::calculate_frame_msssim(&f1, &f2, bit_depth, cs).ok();
        }
        if metric.is_none() || metric == Some("ciede2000") {
            results.ciede2000 = ciede::calculate_frame_ciede(&f1, &f2, bit_depth, cs).ok();
        }
        frames.push(FrameMetrics {
            frame: frames.len(),
            metrics: results,
        });
        progress_callback(frames.len());
    }

    frames
}

#[inline(always)]
fn count_frames<D: Decoder, P: Pixel>(dec1: &mut D, dec2: &mut D) -> u64 {
    let mut frame_number = 0;

    while dec1.read_video_frame::<P>().is_some() && dec2.read_video_frame::<P>().is_some() {
        frame_number += 1;
    }
    frame_number
}

fn total_frames<P: AsRef<Path>>(input1: P, input2: P) -> u64 {
    let mut decoder1 =
        get_decoder(input1).expect("Failed to open input file 1 for counting frames");
    let mut decoder2 =
        get_decoder(input2).expect("Failed to open input file 2 for counting frames");
    if decoder1.get_bit_depth() > 8 {
        count_frames::<_, u16>(&mut decoder1, &mut decoder2)
    } else {
        count_frames::<_, u8>(&mut decoder1, &mut decoder2)
    }
}

#[derive(Debug, Serialize, Default)]
struct Report<'s> {
    base: &'s str,
    comparisons: Vec<MetricsResults>,
}

impl Report<'_> {
    fn print(&self, writer: &mut OutputType) -> Result<(), String> {
        let per_frame = self.comparisons.iter().any(|cmp| cmp.frames.is_some());
        match writer {
            OutputType::JSON(w) => {
                writeln!(w, "{}", serde_json::to_string(&self).unwrap())
                    .map_err(|err| err.to_string())?;
            }
            OutputType::CSV(w) => {
                writeln!(
                    w,
                    "filename,{}psnr,apsnr,psnr_hvs,ssim,msssim,ciede2000",
                    if per_frame { "frame," } else { "" }
                )
                .map_err(|err| err.to_string())?;
                for cmp in self.comparisons.iter() {
                    for (frame, metrics) in cmp.rows(per_frame, ',') {
                        writeln!(
                            w,
                            "{},{}{},{},{},{},{},{}",
                            cmp.filename,
                            frame,
                            metrics.psnr.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.apsnr.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.psnr_hvs.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.ssim.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.msssim.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.ciede2000.unwrap_or(-0.0)
                        )
                        .map_err(|err| err.to_string())?;
                    }
                }
            }
            OutputType::Markdown(w) => {
                writeln!(
                    w,
                    "|filename|{}psnr|apsnr|psnr_hvs|ssim|msssim|ciede2000|\n\
                     |-|{}-|-|-|-|-|-|",
                    if per_frame { "frame|" } else { "" },
                    if per_frame { "-|" } else { "" }
                )
                .map_err(|err| err.to_string())?;
                for cmp in self.comparisons.iter() {
                    for (frame, metrics) in cmp.rows(per_frame, '|') {
                        writeln!(
                            w,
                            "|{}|{}{}|{}|{}|{}|{}|{}|",
                            cmp.filename,
                            frame,
                            metrics.psnr.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.apsnr.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.psnr_hvs.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.ssim.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.msssim.map(|v| v.avg).unwrap_or(-0.0),
                            metrics.ciede2000.unwrap_or(-0.0)
                        )
                        .map_err(|err| err.to_string())?;
                    }
                }
            }
            OutputType::Stdout(_) | OutputType::TEXT(_) => {
                writeln!(writer, "Comparing {}\n", style(self.base).italic().cyan())
                    .map_err(|err| err.to_string())?;
                for cmp in self.comparisons.iter() {
                    writeln!(
                        writer,
                        "\n    {} for {}: \n",
                        style("Results").yellow(),
                        style(&cmp.filename).italic().cyan()
                    )
                    .map_err(|err| err.to_string())?;
                    cmp.metrics.print_text(writer)?;
                    for frame in cmp.frames.iter().flatten() {
                        writeln!(writer, "\n    Frame {}:", frame.frame)
                            .map_err(|err| err.to_string())?;
                        frame.metrics.print_text(writer)?;
                    }
                }
            }
        }

        Ok(())
    }
}

enum OutputType {
    JSON(BufWriter<File>),
    CSV(BufWriter<File>),
    Markdown(BufWriter<File>),
    TEXT(BufWriter<File>),
    Stdout(BufWriter<Stdout>),
}

impl Write for OutputType {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            OutputType::JSON(f)
            | OutputType::CSV(f)
            | OutputType::Markdown(f)
            | OutputType::TEXT(f) => f.write(buf),
            OutputType::Stdout(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            OutputType::JSON(f)
            | OutputType::CSV(f)
            | OutputType::Markdown(f)
            | OutputType::TEXT(f) => f.flush(),
            OutputType::Stdout(s) => s.flush(),
        }
    }
}

trait CliMetric {
    type VideoResult: Serialize;

    fn run<P: AsRef<Path>, F: Fn(usize) + Send>(
        input1: P,
        input2: P,
        progress_callback: F,
    ) -> Option<Self::VideoResult> {
        let mut dec1 = get_decoder(input1).expect("Failed to open input file 1");
        let mut dec2 = get_decoder(input2).expect("Failed to open input file 2");
        Self::calculate_video_metric(&mut dec1, &mut dec2, progress_callback).ok()
    }

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>>;
}

struct Psnr;

impl CliMetric for Psnr {
    type VideoResult = PlanarMetrics;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        psnr::calculate_video_psnr(dec1, dec2, None, progress_callback)
    }
}

struct APsnr;

impl CliMetric for APsnr {
    type VideoResult = PlanarMetrics;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        psnr::calculate_video_apsnr(dec1, dec2, None, progress_callback)
    }
}

struct PsnrHvs;

impl CliMetric for PsnrHvs {
    type VideoResult = PlanarMetrics;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        psnr_hvs::calculate_video_psnr_hvs(dec1, dec2, None, progress_callback)
    }
}

struct Ssim;

impl CliMetric for Ssim {
    type VideoResult = PlanarMetrics;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        ssim::calculate_video_ssim(dec1, dec2, None, progress_callback)
    }
}

struct MsSsim;

impl CliMetric for MsSsim {
    type VideoResult = PlanarMetrics;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        ssim::calculate_video_msssim(dec1, dec2, None, progress_callback)
    }
}

struct Ciede2000;

impl CliMetric for Ciede2000 {
    type VideoResult = f64;

    fn calculate_video_metric<D: Decoder, F: Fn(usize) + Send>(
        dec1: &mut D,
        dec2: &mut D,
        progress_callback: F,
    ) -> Result<Self::VideoResult, Box<dyn Error>> {
        ciede::calculate_video_ciede(dec1, dec2, None, progress_callback)
    }
}

trait PrintResult<T> {
    fn print_result(writer: &mut OutputType, header: &str, result: Option<T>)
        -> Result<(), String>;
}

struct Text;

impl PrintResult<PlanarMetrics> for Text {
    fn print_result(
        writer: &mut OutputType,
        header: &str,
        result: Option<PlanarMetrics>,
    ) -> Result<(), String> {
        if let Some(result) = result {
            writeln!(
                writer,
                "     {:<10} →  Y: {:<8.4} U/Cb: {:<8.4} V/Cr: {:<8.4} Avg value: {:<8.4}",
                style(header).cyan(),
                result.y,
                result.u,
                result.v,
                result.avg
            )
            .map_err(|err| err.to_string())?;
        }
        Ok(())
    }
}

impl PrintResult<f64> for Text {
    fn print_result(
        writer: &mut OutputType,
        header: &str,
        result: Option<f64>,
    ) -> Result<(), String> {
        if let Some(result) = result {
            writeln!(
                writer,
                "     {:<10} →  Delta: {:<8.4}",
                style(header).cyan(),
                result
            )
            .map_err(|err| err.to_string())?;
        }
        Ok(())
    }
}
