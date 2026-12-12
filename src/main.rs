#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

use sona::analysis;
use sona::dsl::{self, RenderOptions};
use sona::json::Json;
use sona::machine::{self, FitOptions};
use sona::mcp;
use sona::pack::{self, PackOptions};
use sona::png;
use sona::presets::{PRESETS, find_preset};
use sona::reverse::{self, ReverseMode, ReverseOptions};
use sona::studio_server;
use sona::wav::{self, WavFormat};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(err) = run(&args) {
        eprintln!("sona error: {}", err);
        process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        print_help();
        return Ok(());
    }

    match args[0].as_str() {
        "render" => cmd_render(&args[1..]),
        "inspect" => cmd_inspect(&args[1..]),
        "judge" => cmd_judge(&args[1..]),
        "compare" => cmd_compare(&args[1..]),
        "reverse" => cmd_reverse(&args[1..]),
        "fit" => cmd_fit(&args[1..]),
        "mutate" => cmd_mutate(&args[1..]),
        "presets" => cmd_presets(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "batch" => cmd_batch(&args[1..]),
        "pack" => cmd_pack(&args[1..]),
        "watch" => cmd_watch(&args[1..]),
        "mcp" => mcp::run_stdio(),
        "studio" => cmd_studio(&args[1..]),
        "docs" | "reference" => {
            println!("{}", dsl::dsl_reference());
            Ok(())
        }
        "-v" | "--version" | "version" => {
            println!("sona {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        other => Err(format!(
            "Unknown command '{}'. Run `sona --help` for usage.",
            other
        )),
    }
}

fn cmd_judge(args: &[String]) -> Result<(), String> {
    use sona::judge::files;
    let mut input = None;
    let mut role = "auto";
    let (mut reference, mut taste, mut ab, mut pick) = (None, None, None, None);
    let mut json = false;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|v| !v.starts_with("--"))
                .ok_or_else(|| format!("Missing value for {arg}"))
        };
        match arg {
            "--json" => json = true,
            "--role" => role = value()?,
            "--ref" => reference = Some(value()?),
            "--taste" => taste = Some(value()?),
            "--ab" => ab = Some((value()?, value()?)),
            "--pick" => pick = Some(value()?),
            path if !path.starts_with('-') && input.is_none() => input = Some(path),
            _ => return Err(format!("Unexpected judge argument: {arg}")),
        }
    }
    if let Some((a, b)) = ab {
        if input.is_some() || reference.is_some() || role != "auto" {
            return Err("--ab accepts only --pick, --taste and --json".into());
        }
        let stats = files::record(
            a,
            b,
            pick.ok_or("--ab needs --pick a|b")?,
            taste.ok_or("--ab needs --taste <profile.json>")?,
        )?;
        println!("{}", stats.to_pretty_string());
        return Ok(());
    }
    if pick.is_some() {
        return Err("--pick requires --ab".into());
    }
    let report = files::input(input.ok_or("Expected <file.wav|file.sona> or --ab")?, role)?;
    let result = files::finish(report, reference, taste)?;
    if json {
        println!("{}", result.to_json().to_pretty_string());
    } else {
        println!("{result}");
    }
    Ok(())
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let mut input_file: Option<String> = None;
    let mut inline_code: Option<String> = None;
    let mut preset_name: Option<String> = None;
    let mut out_wav: Option<String> = None;
    let mut out_png: Option<String> = None;
    let mut sample_rate: Option<u32> = None;
    let mut seed: Option<u64> = None;
    let mut vars: Vec<(String, String)> = Vec::new();
    let mut verify_rules: Option<String> = None;
    let mut json_out = false;
    let mut float32 = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-e" | "--eval" => {
                i += 1;
                inline_code = Some(args.get(i).ok_or("Missing argument for -e")?.clone());
            }
            "--preset" | "-p" => {
                i += 1;
                preset_name = Some(args.get(i).ok_or("Missing argument for --preset")?.clone());
            }
            "-o" | "--out" => {
                i += 1;
                out_wav = Some(args.get(i).ok_or("Missing argument for -o")?.clone());
            }
            "--png" | "--proof" => {
                i += 1;
                out_png = Some(args.get(i).ok_or("Missing argument for --png")?.clone());
            }
            "--rate" | "-r" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --rate")?;
                sample_rate = Some(s.parse().map_err(|_| format!("Invalid sample rate '{}'", s))?);
            }
            "--seed" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --seed")?;
                seed = Some(s.parse().map_err(|_| format!("Invalid seed '{}'", s))?);
            }
            "--var" | "-V" => {
                i += 1;
                let kv = args.get(i).ok_or("Missing argument for --var (use name=value)")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("Invalid --var '{}': expected name=value", kv))?;
                vars.push((k.trim().to_string(), v.trim().to_string()));
            }
            "--verify" => {
                i += 1;
                verify_rules = Some(args.get(i).ok_or("Missing argument for --verify")?.clone());
            }
            "--json" => json_out = true,
            "--f32" => float32 = true,
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(format!("Unknown flag '{}' in render", flag));
            }
            pos => {
                if input_file.is_none() {
                    input_file = Some(pos.to_string());
                } else {
                    return Err(format!("Unexpected positional argument '{}'", pos));
                }
            }
        }
        i += 1;
    }

    let (source, title) = if let Some(p) = preset_name {
        let preset = find_preset(&p).ok_or_else(|| format!("Unknown preset '{}'", p))?;
        (preset.code.to_string(), preset.name.to_string())
    } else if let Some(code) = inline_code {
        (code, "INLINE".to_string())
    } else if let Some(file) = input_file {
        if file == "-" {
            let mut s = String::new();
            io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| format!("Failed reading stdin: {}", e))?;
            (s, "STDIN".to_string())
        } else {
            let s = fs::read_to_string(&file)
                .map_err(|e| format!("Failed to read '{}': {}", file, e))?;
            let stem = Path::new(&file)
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or(&file)
                .to_string();
            (s, stem)
        }
    } else {
        return Err("Provide a .sona file, `-e \"code\"`, or `--preset <name>`".to_string());
    };

    let opts = RenderOptions {
        sample_rate_override: sample_rate,
        seed_override: seed,
        vars,
    };

    let t0 = Instant::now();
    let buf = dsl::render_source(&source, &opts)?;
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let report = analysis::analyze(&buf);
    let wav_fmt = if float32 {
        WavFormat::Float32
    } else {
        WavFormat::Pcm16
    };
    let wav_bytes = wav::encode_wav(&buf, wav_fmt);

    let wav_path = out_wav.unwrap_or_else(|| format!("{}.wav", title.to_ascii_lowercase()));
    if let Some(parent) = Path::new(&wav_path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(&wav_path, &wav_bytes)
        .map_err(|e| format!("Failed to write '{}': {}", wav_path, e))?;

    if let Some(ref png_path) = out_png {
        let png_bytes = png::render_proof_png(&buf, &report, &title);
        if let Some(parent) = Path::new(png_path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(png_path, &png_bytes)
            .map_err(|e| format!("Failed to write '{}': {}", png_path, e))?;
    }

    let verify_rep = match verify_rules {
        Some(ref rules) => Some(analysis::verify_report(&report, rules)?),
        None => None,
    };

    if json_out {
        let mut fields = vec![
            ("output_wav", Json::str(&wav_path)),
            (
                "output_png",
                out_png.as_ref().map(|p| Json::str(p)).unwrap_or(Json::Null),
            ),
            ("wav_bytes", Json::num(wav_bytes.len() as f64)),
            ("render_ms", Json::num((render_ms * 100.0).round() / 100.0)),
            ("analysis", report.to_json()),
        ];
        if let Some(ref v) = verify_rep {
            fields.push(("verify", v.to_json()));
        }
        let payload = Json::obj(fields);
        println!("{}", payload.to_pretty_string());
    } else {
        println!(
            "Rendered {} ({:.2}s, {} Hz, {:.1} KB) in {:.1}ms | QA: {} | Peak: {:.1} dBFS | LUFS: {:.1} | Centroid: {:.0} Hz | HF_DIFF: {:.3}",
            wav_path,
            report.duration_sec,
            report.sample_rate,
            wav_bytes.len() as f64 / 1024.0,
            render_ms,
            report.verdict.to_uppercase(),
            report.peak_dbfs,
            report.integrated_lufs,
            report.spectral_centroid_hz,
            report.hf_diff_max
        );
        if let Some(ref p) = out_png {
            println!("Visual proof written to {}", p);
        }
        for note in &report.notes {
            println!("  {}", note);
        }
        if let Some(ref v) = verify_rep {
            for c in &v.checks {
                println!(
                    "  VERIFY [{}] {} (measured {}, threshold {})",
                    if c.passed { "PASS" } else { "FAIL" },
                    c.expr,
                    c.measured,
                    c.threshold
                );
            }
        }
    }
    if let Some(ref v) = verify_rep {
        if !v.passed {
            return Err("One or more --verify assertions failed".to_string());
        }
    }
    Ok(())
}

fn cmd_inspect(args: &[String]) -> Result<(), String> {
    let mut wav_path: Option<String> = None;
    let mut out_png: Option<String> = None;
    let mut from_ms: Option<f64> = None;
    let mut to_ms: Option<f64> = None;
    let mut verify_rules: Option<String> = None;
    let mut json_out = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--png" | "--proof" => {
                i += 1;
                out_png = Some(args.get(i).ok_or("Missing argument for --png")?.clone());
            }
            "--from" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --from")?;
                from_ms = Some(analysis::parse_time_ms(s)?);
            }
            "--to" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --to")?;
                to_ms = Some(analysis::parse_time_ms(s)?);
            }
            "--verify" => {
                i += 1;
                verify_rules = Some(args.get(i).ok_or("Missing argument for --verify")?.clone());
            }
            "--json" => json_out = true,
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in inspect", flag));
            }
            pos => wav_path = Some(pos.to_string()),
        }
        i += 1;
    }

    let path = wav_path.ok_or(
        "Usage: sona inspect <file.wav> [--from 100ms] [--to 500ms] [--verify rules] [--png proof.png] [--json]",
    )?;
    let bytes = fs::read(&path).map_err(|e| format!("Cannot read '{}': {}", path, e))?;
    let raw_buf = wav::decode_wav(&bytes)?;
    let (buf, report) = if from_ms.is_some() || to_ms.is_some() {
        analysis::analyze_window(&raw_buf, from_ms, to_ms)?
    } else {
        let rep = analysis::analyze(&raw_buf);
        (raw_buf, rep)
    };
    let verify_rep = match verify_rules {
        Some(ref rules) => Some(analysis::verify_report(&report, rules)?),
        None => None,
    };

    if let Some(ref png_path) = out_png {
        let png_bytes = png::render_proof_png(&buf, &report, &path);
        fs::write(png_path, &png_bytes)
            .map_err(|e| format!("Failed writing '{}': {}", png_path, e))?;
    }

    if json_out {
        if let Some(ref v) = verify_rep {
            let payload = Json::obj([
                ("analysis", report.to_json()),
                ("verify", v.to_json()),
            ]);
            println!("{}", payload.to_pretty_string());
        } else {
            println!("{}", report.to_json().to_pretty_string());
        }
    } else {
        println!(
            "Inspected {} [{:.0}ms..{:.0}ms] ({:.2}s, {} Hz) | QA: {} | Peak: {:.1} dBFS | LUFS: {:.1} | Clip: {} | HF_DIFF: {:.3}",
            path,
            report.window_from_ms,
            report.window_to_ms,
            report.duration_sec,
            report.sample_rate,
            report.verdict.to_uppercase(),
            report.peak_dbfs,
            report.integrated_lufs,
            report.clipping_samples,
            report.hf_diff_max
        );
        for note in &report.notes {
            println!("  {}", note);
        }
        for ev in report.events.iter().filter(|e| e.kind != "onset").take(8) {
            println!(
                "  EVENT [{}] {:.1}ms..{:.1}ms ({}): {}",
                ev.kind.to_uppercase(),
                ev.t_start_ms,
                ev.t_end_ms,
                ev.channel,
                ev.detail
            );
        }
        if let Some(ref v) = verify_rep {
            for c in &v.checks {
                println!(
                    "  VERIFY [{}] {} (measured {}, threshold {})",
                    if c.passed { "PASS" } else { "FAIL" },
                    c.expr,
                    c.measured,
                    c.threshold
                );
            }
        }
    }
    if let Some(ref v) = verify_rep {
        if !v.passed {
            return Err("One or more --verify assertions failed".to_string());
        }
    }
    Ok(())
}

fn cmd_presets(args: &[String]) -> Result<(), String> {
    if let Some(name) = args.first() {
        if name == "--json" {
            let items: Vec<Json> = PRESETS
                .iter()
                .map(|p| {
                    Json::obj([
                        ("name", Json::str(p.name)),
                        ("category", Json::str(p.category)),
                        ("description", Json::str(p.description)),
                    ])
                })
                .collect();
            println!("{}", Json::Array(items).to_pretty_string());
            return Ok(());
        }
        let p = find_preset(name).ok_or_else(|| format!("Unknown preset '{}'", name))?;
        println!("{}", p.code);
        return Ok(());
    }
    println!("{:<22} {:<9} {}", "PRESET", "CATEGORY", "DESCRIPTION");
    println!("{}", "-".repeat(78));
    for p in PRESETS {
        println!("{:<22} {:<9} {}", p.name, p.category, p.description);
    }
    Ok(())
}

fn cmd_check(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .ok_or("Usage: sona check <file.sona>")?;
    let src = fs::read_to_string(path).map_err(|e| format!("Failed reading '{}': {}", path, e))?;
    dsl::validate_source(&src)?;
    println!("OK: {} is valid", path);
    Ok(())
}

fn cmd_batch(args: &[String]) -> Result<(), String> {
    let mut in_dir: Option<String> = None;
    let mut out_dir = "dist-audio".to_string();
    let mut with_png = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out_dir = args.get(i).ok_or("Missing argument for -o")?.clone();
            }
            "--png" => with_png = true,
            pos => in_dir = Some(pos.to_string()),
        }
        i += 1;
    }

    let src_dir = in_dir.ok_or("Usage: sona batch <input_dir> -o <output_dir> [--png]")?;
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let mut entries: Vec<PathBuf> = fs::read_dir(&src_dir)
        .map_err(|e| format!("Cannot read '{}': {}", src_dir, e))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sona"))
        .collect();
    entries.sort();

    if entries.is_empty() {
        return Err(format!("No .sona files found in '{}'", src_dir));
    }

    let mut manifest = Vec::new();
    let t_all = Instant::now();

    for path in entries {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("asset")
            .to_string();
        let code = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let buf = dsl::render_source(&code, &RenderOptions::default())
            .map_err(|e| format!("{}: {}", path.display(), e))?;
        let report = analysis::analyze(&buf);
        let wav_path = Path::new(&out_dir).join(format!("{}.wav", stem));
        fs::write(&wav_path, wav::encode_wav(&buf, WavFormat::Pcm16)).map_err(|e| e.to_string())?;
        if with_png {
            let png_path = Path::new(&out_dir).join(format!("{}.png", stem));
            fs::write(&png_path, png::render_proof_png(&buf, &report, &stem))
                .map_err(|e| e.to_string())?;
        }
        println!(
            "  [{}] {} -> {} ({:.2}s, {:.1} LUFS)",
            report.verdict.to_uppercase(),
            path.display(),
            wav_path.display(),
            report.duration_sec,
            report.integrated_lufs
        );
        manifest.push(Json::obj([
            ("name", Json::str(&stem)),
            ("source", Json::str(path.display().to_string())),
            ("wav", Json::str(wav_path.display().to_string())),
            ("analysis", report.to_json()),
        ]));
    }

    let manifest_path = Path::new(&out_dir).join("manifest.json");
    fs::write(&manifest_path, Json::Array(manifest).to_pretty_string())
        .map_err(|e| e.to_string())?;
    println!(
        "Batch complete in {:.1}ms -> {}",
        t_all.elapsed().as_secs_f64() * 1000.0,
        manifest_path.display()
    );
    Ok(())
}

fn cmd_compare(args: &[String]) -> Result<(), String> {
    let mut files: Vec<String> = Vec::new();
    let mut out_png: Option<String> = None;
    let mut from_ms: Option<f64> = None;
    let mut to_ms: Option<f64> = None;
    let mut json_out = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json_out = true,
            "--png" | "--proof" => {
                i += 1;
                out_png = Some(args.get(i).ok_or("Missing argument for --png")?.clone());
            }
            "--from" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --from")?;
                from_ms = Some(analysis::parse_time_ms(s)?);
            }
            "--to" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --to")?;
                to_ms = Some(analysis::parse_time_ms(s)?);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in compare", flag));
            }
            pos => files.push(pos.to_string()),
        }
        i += 1;
    }
    if files.len() != 2 {
        return Err(
            "Usage: sona compare <reference.wav> <candidate.wav> [--from 0ms] [--to 500ms] [--png diff.png] [--json]"
                .to_string(),
        );
    }
    let ref_bytes =
        fs::read(&files[0]).map_err(|e| format!("Cannot read '{}': {}", files[0], e))?;
    let cand_bytes =
        fs::read(&files[1]).map_err(|e| format!("Cannot read '{}': {}", files[1], e))?;
    let raw_ref = wav::decode_wav(&ref_bytes)?;
    let raw_cand = wav::decode_wav(&cand_bytes)?;
    let (ref_buf, cand_buf, rep) = if from_ms.is_some() || to_ms.is_some() {
        analysis::compare_window(&raw_ref, &raw_cand, from_ms, to_ms)?
    } else {
        let rep = analysis::compare(&raw_ref, &raw_cand);
        (raw_ref, raw_cand, rep)
    };

    if let Some(ref png_path) = out_png {
        let png_bytes = png::render_compare_png(
            &ref_buf,
            &cand_buf,
            &rep,
            &format!("{} VS {}", files[0], files[1]),
            None,
        );
        if let Some(parent) = Path::new(png_path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(png_path, &png_bytes)
            .map_err(|e| format!("Failed writing '{}': {}", png_path, e))?;
    }

    if json_out {
        println!("{}", rep.to_json().to_pretty_string());
    } else {
        println!(
            "Compare {} vs {} | Match: {:.1}% | Perceptual: {:.1}% (Spectral {:.1}%, Envelope {:.1}%, Lag {:+.1}ms)",
            files[0],
            files[1],
            rep.overall_match_pct,
            rep.perceptual_match_pct,
            rep.spectral_similarity_pct,
            rep.envelope_similarity_pct,
            rep.lag_ms
        );
        println!(
            "  Deltas: LUFS {:+.1} | Peak {:+.1} dB | Centroid {:+.0} Hz | Duration {:+.2}s | Width {:+.2}",
            rep.delta_lufs,
            rep.delta_peak_dbfs,
            rep.delta_centroid_hz,
            rep.delta_duration_sec,
            rep.delta_stereo_width
        );
        for cell in rep.worst_cells.iter().take(4) {
            println!(
                "  Cell [{:.0}..{:.0}ms | {:.0}-{:.0}Hz]: {:+.1} dB ({})",
                cell.t_start_ms,
                cell.t_end_ms,
                cell.band_lo_hz,
                cell.band_hi_hz,
                cell.delta_db,
                cell.likely_cause
            );
        }
        for hint in &rep.hints {
            println!("  Hint: {}", hint);
        }
        if let Some(p) = out_png {
            println!("Comparison proof written to {}", p);
        }
    }
    Ok(())
}

fn cmd_reverse(args: &[String]) -> Result<(), String> {
    let mut input_wav: Option<String> = None;
    let mut out_sona: Option<String> = None;
    let mut out_wav: Option<String> = None;
    let mut out_png: Option<String> = None;
    let mut mode = ReverseMode::HiFi;
    let mut max_iters = 48usize;
    let mut effort = None;
    let mut json_out = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out_sona = Some(args.get(i).ok_or("Missing argument for -o")?.clone());
            }
            "--mode" | "-m" => {
                i += 1;
                let m = args.get(i).ok_or("Missing argument for --mode (hifi|synth|smart|ddsp|bank|auto)")?;
                mode = ReverseMode::parse(m)?;
            }
            "--effort" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --effort")?;
                effort = Some(s
                    .parse::<f64>()
                    .map_err(|_| format!("Invalid --effort '{}'", s))?
                    .clamp(0.05, 3.0));
            }
            "--wav" => {
                i += 1;
                out_wav = Some(args.get(i).ok_or("Missing argument for --wav")?.clone());
            }
            "--png" | "--proof" => {
                i += 1;
                out_png = Some(args.get(i).ok_or("Missing argument for --png")?.clone());
            }
            "--iters" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --iters")?;
                max_iters = s
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid --iters '{}'", s))?
                    .clamp(12, 200);
            }
            "--json" => json_out = true,
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in reverse", flag));
            }
            pos => input_wav = Some(pos.to_string()),
        }
        i += 1;
    }

    let wav_path = input_wav.ok_or(
        "Usage: sona reverse <input.wav> [--mode hifi|synth|smart|ddsp|bank|auto] [-o out.sona] [--wav reconstructed.wav] [--png proof.png] [--iters 48] [--json]",
    )?;
    let bytes = fs::read(&wav_path).map_err(|e| format!("Cannot read '{}': {}", wav_path, e))?;
    let reference = wav::decode_wav(&bytes)?;
    let label = Path::new(&wav_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&wav_path)
        .to_string();

    let effort = effort.unwrap_or(if mode == ReverseMode::Auto { 0.1 } else { 0.25 });
    let t0 = Instant::now();
    let res = reverse::reverse_audio(&reference, &ReverseOptions { mode, max_iters, effort, label })?;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if let Some(ref p) = out_sona {
        if let Some(parent) = Path::new(p).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(p, &res.code).map_err(|e| format!("Failed writing '{}': {}", p, e))?;
    }
    if let Some(ref p) = out_wav {
        let wav_bytes = wav::encode_wav(&res.reconstructed, WavFormat::Pcm16);
        fs::write(p, &wav_bytes).map_err(|e| format!("Failed writing '{}': {}", p, e))?;
    }
    if let Some(ref p) = out_png {
        let badge = format!("{}X COMP", res.compression_ratio.round() as u64);
        let diff_png = png::render_compare_png(
            &reference,
            &res.reconstructed,
            &res.comparison,
            &format!("{} -> {}", wav_path, res.archetype),
            Some(&badge),
        );
        if let Some(parent) = Path::new(p).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(p, &diff_png).map_err(|e| format!("Failed writing '{}': {}", p, e))?;
    }

    if json_out {
        println!("{}", res.to_json().to_pretty_string());
    } else {
        println!(
            "Reversed {} -> archetype '{}' in {:.1}ms ({} iters) | Match: {:.1}% (Spectral {:.1}%, Envelope {:.1}%) | {:.0}x smaller ({} B vs {} B)",
            wav_path,
            res.archetype,
            elapsed_ms,
            res.iterations,
            res.comparison.overall_match_pct,
            res.comparison.spectral_similarity_pct,
            res.comparison.envelope_similarity_pct,
            res.compression_ratio,
            res.code.len(),
            bytes.len()
        );
        if let Some(p) = out_sona {
            println!("Saved .sona script to {}", p);
        } else {
            println!("\n{}", res.code);
        }
        if let Some(p) = out_wav {
            println!("Saved reconstructed WAV to {}", p);
        }
        if let Some(p) = out_png {
            println!("Saved split-screen comparison proof to {}", p);
        }
    }
    Ok(())
}

fn cmd_mutate(args: &[String]) -> Result<(), String> {
    let mut input_sona: Option<String> = None;
    let mut out_dir = "mutations".to_string();
    let mut count = 6usize;
    let mut with_png = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out_dir = args.get(i).ok_or("Missing argument for -o")?.clone();
            }
            "-n" | "--count" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --count")?;
                count = s
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid --count '{}'", s))?
                    .clamp(1, 64);
            }
            "--png" => with_png = true,
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in mutate", flag));
            }
            pos => input_sona = Some(pos.to_string()),
        }
        i += 1;
    }

    let path = input_sona
        .ok_or("Usage: sona mutate <patch.sona> [--count 6] [-o out_dir] [--png]")?;
    let source = fs::read_to_string(&path)
        .map_err(|e| format!("Failed reading '{}': {}", path, e))?;
    let stem = Path::new(&path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("patch");
    let params = dsl::extract_params(&source)?;

    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    let mut manifest = Vec::new();
    let phi = 0.618_033_988_749_895f64;

    for idx in 0..count {
        let mut vars = Vec::new();
        let mut vars_json = Vec::new();
        for (p_i, p) in params.iter().enumerate() {
            // Quasi-random golden-ratio sequence across [min..max] so every variant is distinct
            let u = ((idx as f64 + 1.0) * (phi + p_i as f64 * 0.137)) % 1.0;
            let val = match (p.min, p.max) {
                (Some(lo), Some(hi)) if hi > lo => {
                    if lo > 0.0 && hi / lo > 4.0 {
                        lo * (hi / lo).powf(u)
                    } else {
                        lo + (hi - lo) * u
                    }
                }
                _ => p.default_value * (0.75 + 0.5 * u),
            };
            let formatted = format!("{:.3}{}", val, dsl::unit_suffix(p.unit));
            vars.push((p.name.clone(), formatted.clone()));
            vars_json.push((p.name.as_str(), Json::str(formatted)));
        }

        let seed = 1000 + (idx as u64 + 1) * 7919;
        let opts = RenderOptions {
            sample_rate_override: None,
            seed_override: Some(seed),
            vars,
        };
        let buf = dsl::render_source(&source, &opts)?;
        let report = analysis::analyze(&buf);
        let name = format!("{}_var{:02}", stem, idx + 1);
        let wav_path = Path::new(&out_dir).join(format!("{}.wav", name));
        fs::write(&wav_path, wav::encode_wav(&buf, WavFormat::Pcm16))
            .map_err(|e| e.to_string())?;
        if with_png {
            let png_path = Path::new(&out_dir).join(format!("{}.png", name));
            fs::write(&png_path, png::render_proof_png(&buf, &report, &name))
                .map_err(|e| e.to_string())?;
        }
        println!(
            "  [{}] {} (seed={}, {:.2}s, {:.1} LUFS, centroid {:.0} Hz)",
            report.verdict.to_uppercase(),
            wav_path.display(),
            seed,
            report.duration_sec,
            report.integrated_lufs,
            report.spectral_centroid_hz
        );
        manifest.push(Json::obj([
            ("id", Json::str(&name)),
            ("seed", Json::num(seed as f64)),
            ("vars", Json::obj(vars_json)),
            ("wav", Json::str(wav_path.display().to_string())),
            ("analysis", report.to_json()),
        ]));
    }

    let manifest_path = Path::new(&out_dir).join("mutations.json");
    fs::write(&manifest_path, Json::Array(manifest).to_pretty_string())
        .map_err(|e| e.to_string())?;
    println!(
        "Generated {} variations in {:.1}ms -> {}",
        count,
        t0.elapsed().as_secs_f64() * 1000.0,
        manifest_path.display()
    );
    Ok(())
}

fn parse_pack_options(args: &[String]) -> Result<PackOptions, String> {
    let mut in_dir: Option<String> = None;
    let mut out_dir = "dist-audio".to_string();
    let mut with_png = false;
    let mut strict = false;
    let mut ts_out: Option<PathBuf> = None;
    let mut gd_out: Option<PathBuf> = None;
    let mut cs_out: Option<PathBuf> = None;
    let mut base_url = "/audio".to_string();
    let mut sample_rate: Option<u32> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--out" => {
                i += 1;
                out_dir = args.get(i).ok_or("Missing argument for -o")?.clone();
            }
            "--ts" => {
                i += 1;
                ts_out = Some(PathBuf::from(args.get(i).ok_or("Missing argument for --ts")?));
            }
            "--gd" => {
                i += 1;
                gd_out = Some(PathBuf::from(args.get(i).ok_or("Missing argument for --gd")?));
            }
            "--cs" => {
                i += 1;
                cs_out = Some(PathBuf::from(args.get(i).ok_or("Missing argument for --cs")?));
            }
            "--base-url" => {
                i += 1;
                base_url = args.get(i).ok_or("Missing argument for --base-url")?.clone();
            }
            "--rate" | "-r" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --rate")?;
                sample_rate = Some(s.parse().map_err(|_| format!("Invalid sample rate '{}'", s))?);
            }
            "--png" => with_png = true,
            "--strict" => strict = true,
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in pack/watch", flag));
            }
            pos => in_dir = Some(pos.to_string()),
        }
        i += 1;
    }

    let src_dir = in_dir.ok_or(
        "Usage: sona pack|watch <input_dir> -o <output_dir> [--ts audio.ts] [--gd audio.gd] [--cs AudioPack.cs] [--base-url /audio] [--png] [--strict]",
    )?;

    Ok(PackOptions {
        input_dir: PathBuf::from(src_dir),
        out_dir: PathBuf::from(&out_dir),
        with_png,
        strict,
        ts_out,
        gd_out,
        cs_out,
        base_url,
        sample_rate,
    })
}

fn cmd_pack(args: &[String]) -> Result<(), String> {
    let opts = parse_pack_options(args)?;
    let summary = pack::build_pack(&opts)?;
    for a in &summary.assets {
        println!(
            "  [{}] {} -> {} ({:.2}s, {:.1} LUFS, {:.1} KB)",
            a.report.verdict.to_uppercase(),
            a.source_file,
            a.wav_file,
            a.report.duration_sec,
            a.report.integrated_lufs,
            a.wav_bytes as f64 / 1024.0
        );
    }
    println!(
        "Pack built: {} asset(s) ({} pass, {} warn, {} fail) in {:.1}ms -> {}",
        summary.assets.len(),
        summary.passed,
        summary.warned,
        summary.failed,
        summary.elapsed_ms,
        opts.out_dir.display()
    );
    if let Some(p) = opts.ts_out {
        println!("TypeScript player written to {}", p.display());
    }
    if let Some(p) = opts.gd_out {
        println!("GDScript helper written to {}", p.display());
    }
    if let Some(p) = opts.cs_out {
        println!("Unity C# helper written to {}", p.display());
    }
    Ok(())
}

fn cmd_watch(args: &[String]) -> Result<(), String> {
    let opts = parse_pack_options(args)?;
    println!(
        "sona watch: monitoring '{}' -> '{}' (Ctrl+C to stop)",
        opts.input_dir.display(),
        opts.out_dir.display()
    );

    let snapshot = |dir: &Path| -> Vec<(PathBuf, std::time::SystemTime, u64)> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("sona") {
                    if let Ok(m) = e.metadata() {
                        let t = m.modified().unwrap_or(std::time::UNIX_EPOCH);
                        out.push((p, t, m.len()));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };

    let mut prev = Vec::new();
    loop {
        let cur = snapshot(&opts.input_dir);
        if cur != prev {
            match pack::build_pack(&opts) {
                Ok(s) => println!(
                    "[watch] Rebuilt {} asset(s) ({} pass, {} warn) in {:.1}ms",
                    s.assets.len(),
                    s.passed,
                    s.warned,
                    s.elapsed_ms
                ),
                Err(e) => eprintln!("[watch] Build error: {}", e),
            }
            prev = cur;
        }
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
}

fn cmd_fit(args: &[String]) -> Result<(), String> {
    let mut soft_paths: Vec<String> = Vec::new();
    let mut hard_paths: Vec<String> = Vec::new();
    let mut out_sona: Option<String> = None;
    let mut out_wav: Option<String> = None;
    let mut label = "object".to_string();
    let mut max_modes = 8usize;
    let mut duration_sec: Option<f64> = None;
    let mut json_out = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--soft" | "-s" => {
                i += 1;
                while i < args.len() && !args[i].starts_with('-') {
                    soft_paths.push(args[i].clone());
                    i += 1;
                }
                continue;
            }
            "--hard" | "-H" => {
                i += 1;
                while i < args.len() && !args[i].starts_with('-') {
                    hard_paths.push(args[i].clone());
                    i += 1;
                }
                continue;
            }
            "-o" | "--out" => {
                i += 1;
                out_sona = Some(args.get(i).ok_or("Missing argument for -o")?.clone());
            }
            "--wav" => {
                i += 1;
                out_wav = Some(args.get(i).ok_or("Missing argument for --wav")?.clone());
            }
            "--name" | "-n" => {
                i += 1;
                label = args.get(i).ok_or("Missing argument for --name")?.clone();
            }
            "--modes" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --modes")?;
                max_modes = s
                    .parse()
                    .map_err(|_| format!("Invalid --modes '{}'", s))?;
            }
            "--duration" => {
                i += 1;
                let s = args.get(i).ok_or("Missing argument for --duration")?;
                duration_sec = Some(
                    s.trim_end_matches('s')
                        .parse()
                        .map_err(|_| format!("Invalid --duration '{}'", s))?,
                );
            }
            "--json" => json_out = true,
            flag if flag.starts_with('-') => {
                return Err(format!("Unknown flag '{}' in fit", flag));
            }
            pos => {
                soft_paths.push(pos.to_string());
            }
        }
        i += 1;
    }

    if soft_paths.is_empty() {
        return Err(
            "Usage: sona fit --soft <soft1.wav...> [--hard <hard1.wav...>] [-o machine.sona] [--name label] [--json]"
                .to_string(),
        );
    }

    let load_wavs = |paths: &[String]| -> Result<Vec<sona::dsp::AudioBuffer>, String> {
        let mut out = Vec::with_capacity(paths.len());
        for p in paths {
            let bytes = fs::read(p).map_err(|e| format!("Failed to read '{}': {}", p, e))?;
            let buf = wav::decode_wav(&bytes)
                .map_err(|e| format!("Failed to decode WAV '{}': {}", p, e))?;
            out.push(buf);
        }
        Ok(out)
    };

    let t0 = Instant::now();
    let soft_bufs = load_wavs(&soft_paths)?;
    let hard_bufs = load_wavs(&hard_paths)?;
    let opts = FitOptions {
        label,
        duration_sec,
        max_modes,
    };
    let res = machine::fit_sound_machine(&soft_bufs, &hard_bufs, &opts)?;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let preview_buf = dsl::render_source(&res.code, &RenderOptions::default())?;
    let preview_qa = analysis::analyze(&preview_buf);

    if let Some(ref p) = out_sona {
        if let Some(parent) = Path::new(p).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(p, &res.code).map_err(|e| format!("Failed to write '{}': {}", p, e))?;
    }
    if let Some(ref p) = out_wav {
        if let Some(parent) = Path::new(p).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let wav_bytes = wav::encode_wav(&preview_buf, WavFormat::Pcm16);
        fs::write(p, wav_bytes).map_err(|e| format!("Failed to write '{}': {}", p, e))?;
    }

    if json_out {
        let out = Json::obj([
            ("elapsed_ms", Json::num((elapsed_ms * 10.0).round() / 10.0)),
            ("fit", res.to_json()),
            ("preview_qa", preview_qa.to_json()),
        ]);
        println!("{}", out.to_pretty_string());
    } else {
        println!(
            "Fitted Sound Machine '{}' from {} soft + {} hard take(s) -> {} mode(s), {} lines in {:.1}ms (QA: {})",
            opts.label,
            res.soft_take_count,
            res.hard_take_count,
            res.modes.len(),
            res.line_count,
            elapsed_ms,
            preview_qa.verdict.to_uppercase()
        );
        if let Some(p) = out_sona {
            println!("Wrote {}", p);
        } else {
            println!("\n{}", res.code);
        }
    }
    Ok(())
}

fn cmd_studio(args: &[String]) -> Result<(), String> {
    let mut host = "127.0.0.1".to_string();
    let mut port = 4410u16;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--port" | "-p" => {
                i += 1;
                let s = args.get(i).ok_or("Missing port")?;
                port = s.parse().map_err(|_| format!("Invalid port '{}'", s))?;
            }
            "--host" => {
                i += 1;
                host = args.get(i).ok_or("Missing host")?.clone();
            }
            other => return Err(format!("Unknown studio flag '{}'", other)),
        }
        i += 1;
    }
    studio_server::serve(&host, port)
}

fn print_help() {
    println!(
        r#"sona {} — Pure-Rust declarative procedural audio & sound-design engine for AI agents

USAGE:
  sona render <file.sona | -e "code" | --preset NAME> [-o out.wav] [--png proof.png] [--var k=v] [--verify rules] [--rate 48000] [--seed N] [--json]
  sona reverse <input.wav> [--mode hifi|synth|smart|ddsp|bank|auto] [--effort N] [-o out.sona] [--wav rec.wav] [--png diff.png] [--iters 48] [--json]
    auto compares gradient recipes and banks; effort defaults to 0.1 for auto, 0.25 otherwise
  sona fit --soft <soft.wav...> [--hard <hard.wav...>] [-o machine.sona] [--wav preview.wav] [--name label] [--json]
  sona mutate <patch.sona> [--count 6] [-o out_dir] [--png]
  sona inspect <file.wav> [--from 0ms] [--to 500ms] [--verify rules] [--png proof.png] [--json]
  sona judge <file.wav|file.sona> [--role auto|ui-click|kick|snare|sfx-impact|pad|voice|music] [--ref wav-or-dir] [--taste taste.json] [--json]
  sona judge --ab <a.wav> <b.wav> --pick a|b --taste taste.json [--json]
  sona compare <reference.wav> <candidate.wav> [--from 0ms] [--to 500ms] [--png diff.png] [--json]
  sona presets [NAME | --json]
  sona check <file.sona>
  sona batch <dir> -o <out_dir> [--png]
  sona pack <dir> -o <out_dir> [--ts audio.ts] [--gd audio.gd] [--cs AudioPack.cs] [--base-url /audio] [--png] [--strict]
  sona watch <dir> -o <out_dir> [--ts audio.ts] [--gd audio.gd] [--cs AudioPack.cs] [--png] [--strict]
  sona studio [--port 4410] [--host 127.0.0.1]
  sona mcp
  sona docs

EXAMPLES:
  sona render --preset ui-confirm -o confirm.wav --png confirm.png
  sona render -e 'bell(E6) |> reverb(room=0.5, mix=0.3) |> normalize(-14LUFS) |> limit(-1dB)' -o chime.wav
  sona studio --port 4410
  sona mcp
"#,
        env!("CARGO_PKG_VERSION")
    );
}
