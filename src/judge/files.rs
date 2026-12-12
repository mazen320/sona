//! Native-only paths shared by the CLI and MCP. Browser requests never
//! interpret strings as server-side paths.
use super::*;
use crate::{json, wav};
use std::{fs, io::Write, path::Path};

fn is_wav(path: &Path) -> bool {
    path.extension().is_some_and(|s| s.eq_ignore_ascii_case("wav"))
}

fn read_wav(path: &Path) -> Result<AudioBuffer, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    wav::decode_wav(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn input(path: &str, role: &str) -> Result<Report, String> {
    let file = Path::new(path);
    if is_wav(file) {
        judge_audio(&read_wav(file)?, role)
    } else if file.extension().is_some_and(|s| s.eq_ignore_ascii_case("sona")) {
        judge_source(
            &fs::read_to_string(file).map_err(|e| format!("{path}: {e}"))?,
            &RenderOptions::default(),
            role,
        )
    } else {
        Err("Expected .wav or .sona input".into())
    }
}

fn read_profile(path: &str) -> Result<Profile, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    Profile::parse(&json::parse(&text)?)
}

pub fn finish(mut report: Report, reference: Option<&str>, taste: Option<&str>) -> Result<Report, String> {
    if let Some(path) = reference {
        let mut pack = ReferencePack::default();
        if Path::new(path).is_dir() {
            for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
                let file = entry.map_err(|e| e.to_string())?.path();
                if file.is_file() && is_wav(&file) {
                    pack.add(&read_wav(&file)?)?;
                }
            }
        } else {
            pack.add(&read_wav(Path::new(path))?)?;
        }
        report.apply_references(&pack)?;
    }
    if let Some(path) = taste {
        report.apply_taste(&read_profile(path)?)?;
    }
    Ok(report)
}

impl std::fmt::Display for Report {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn text<'a>(j: &'a Json, key: &str) -> &'a str {
            j.get(key).and_then(Json::as_str).unwrap_or("")
        }
        writeln!(
            out,
            "Technical: {} | psychoacoustic: {:.1}/100 | {} fit: {:.1}/100",
            text(&self.technical, "verdict"),
            self.psychoacoustic_score,
            self.role,
            self.role_fit_score
        )?;
        if let Some((score, detail)) = &self.reference {
            writeln!(out, "Reference fit: {score:.1}/100")?;
            if let Some(Json::Array(fixes)) = detail.get("fixes") {
                for fix in fixes {
                    writeln!(out, "  |> {}", fix.as_str().unwrap_or_default())?;
                }
            }
        }
        if let Some((score, drivers)) = &self.taste {
            writeln!(out, "Taste: {score:.1}/100")?;
            for direction in ["positive", "negative"] {
                if let Some(Json::Array(terms)) = drivers.get(direction) {
                    for term in terms {
                        writeln!(
                            out,
                            "  {:+.2}  {}",
                            term.get("log_odds").and_then(Json::as_f64).unwrap_or_default(),
                            text(term, "feature")
                        )?;
                    }
                }
            }
        }
        for d in &self.defects {
            writeln!(
                out,
                "  {:>6.0} ms  {}: {} → |> {}",
                d.get("t_start_ms").and_then(Json::as_f64).unwrap_or_default(),
                text(d, "kind"),
                text(d, "detail"),
                text(d, "fix")
            )?;
        }
        write!(out, "Aliasing: ")?;
        if let Some(db) = self.metrics.alias_db {
            write!(out, "{db:.1} dB · ")?;
        }
        write!(out, "{}\n{NOTE}", self.alias_note)
    }
}

pub fn record(a: &str, b: &str, pick: &str, path: &str) -> Result<Json, String> {
    fn features(path: &str) -> Result<Features, String> {
        let audio = read_wav(Path::new(path))?;
        validate(&audio)?;
        if audio.peak_linear() < 1e-4 {
            return Err("Silent A/B candidate".into());
        }
        Ok(measure::measure(&audio, None).features())
    }
    let (a, b) = (features(a)?, features(b)?);
    // Serialize read/modify/write and never truncate a valid profile on a failed save.
    let tmp = format!("{path}.tmp");
    let mut file = fs::File::create_new(&tmp).map_err(|e| format!("{tmp}: {e}"))?;
    let result = (|| {
        let mut profile = if Path::new(path).try_exists().map_err(|e| e.to_string())? {
            read_profile(path)?
        } else {
            Profile::default()
        };
        profile.record(a, b, pick)?;
        file.write_all(profile.to_json().to_compact_string().as_bytes())
            .map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(profile.statistics())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
