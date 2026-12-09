//! QA-gated `.sona` sound pack compiler + zero-dependency TypeScript & GDScript bindings generator.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::analysis::{self, AcousticReport};
use crate::dsl::{self, RenderOptions};
use crate::json::Json;
use crate::png;
use crate::wav::{self, WavFormat};

pub struct PackOptions {
    pub input_dir: PathBuf,
    pub out_dir: PathBuf,
    pub with_png: bool,
    pub strict: bool,
    pub ts_out: Option<PathBuf>,
    pub gd_out: Option<PathBuf>,
    pub cs_out: Option<PathBuf>,
    pub base_url: String,
    pub sample_rate: Option<u32>,
}

pub struct PackedAsset {
    pub id: String,
    pub source_file: String,
    pub wav_file: String,
    pub wav_bytes: usize,
    pub report: AcousticReport,
}

pub struct PackSummary {
    pub assets: Vec<PackedAsset>,
    pub elapsed_ms: f64,
    pub passed: usize,
    pub warned: usize,
    pub failed: usize,
}

pub fn build_pack(opts: &PackOptions) -> Result<PackSummary, String> {
    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| format!("Failed creating output dir '{}': {}", opts.out_dir.display(), e))?;

    let mut entries: Vec<PathBuf> = fs::read_dir(&opts.input_dir)
        .map_err(|e| format!("Cannot read '{}': {}", opts.input_dir.display(), e))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sona"))
        .collect();
    entries.sort();

    if entries.is_empty() {
        return Err(format!("No .sona files found in '{}'", opts.input_dir.display()));
    }

    let t0 = Instant::now();
    let mut assets = Vec::with_capacity(entries.len());
    let mut passed = 0usize;
    let mut warned = 0usize;
    let mut failed = 0usize;
    let mut manifest_items = Vec::with_capacity(entries.len());

    let render_opts = RenderOptions {
        sample_rate_override: opts.sample_rate,
        ..RenderOptions::default()
    };

    for path in entries {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("asset")
            .to_string();
        let code = fs::read_to_string(&path)
            .map_err(|e| format!("Failed reading '{}': {}", path.display(), e))?;
        let buf = dsl::render_source(&code, &render_opts)
            .map_err(|e| format!("{}: {}", path.display(), e))?;
        let report = analysis::analyze(&buf);

        match report.verdict.as_str() {
            "pass" => passed += 1,
            "warn" => warned += 1,
            _ => failed += 1,
        }

        let wav_filename = format!("{}.wav", stem);
        let wav_path = opts.out_dir.join(&wav_filename);
        let wav_data = wav::encode_wav(&buf, WavFormat::Pcm16);
        let wav_bytes = wav_data.len();
        fs::write(&wav_path, &wav_data)
            .map_err(|e| format!("Failed writing '{}': {}", wav_path.display(), e))?;

        if opts.with_png {
            let png_path = opts.out_dir.join(format!("{}.png", stem));
            fs::write(&png_path, png::render_proof_png(&buf, &report, &stem))
                .map_err(|e| format!("Failed writing '{}': {}", png_path.display(), e))?;
        }

        manifest_items.push(Json::obj([
            ("id", Json::str(&stem)),
            ("file", Json::str(&wav_filename)),
            ("source", Json::str(path.display().to_string())),
            ("bytes", Json::num(wav_bytes as f64)),
            ("duration_sec", Json::num((report.duration_sec * 1000.0).round() / 1000.0)),
            ("verdict", Json::str(&report.verdict)),
            ("analysis", report.to_json()),
        ]));

        assets.push(PackedAsset {
            id: stem,
            source_file: path.display().to_string(),
            wav_file: wav_filename,
            wav_bytes,
            report,
        });
    }

    let manifest = Json::obj([
        ("generator", Json::str(format!("sona {}", env!("CARGO_PKG_VERSION")))),
        ("count", Json::num(assets.len() as f64)),
        ("passed", Json::num(passed as f64)),
        ("warned", Json::num(warned as f64)),
        ("failed", Json::num(failed as f64)),
        ("assets", Json::Array(manifest_items)),
    ]);
    let manifest_path = opts.out_dir.join("manifest.json");
    fs::write(&manifest_path, manifest.to_pretty_string())
        .map_err(|e| format!("Failed writing manifest: {}", e))?;

    if let Some(ref ts_path) = opts.ts_out {
        ensure_parent(ts_path)?;
        let ts_code = generate_typescript_bindings(&assets, &opts.base_url);
        fs::write(ts_path, ts_code)
            .map_err(|e| format!("Failed writing TypeScript bindings '{}': {}", ts_path.display(), e))?;
    }

    if let Some(ref gd_path) = opts.gd_out {
        ensure_parent(gd_path)?;
        let gd_code = generate_gdscript_bindings(&assets, &opts.base_url);
        fs::write(gd_path, gd_code)
            .map_err(|e| format!("Failed writing GDScript bindings '{}': {}", gd_path.display(), e))?;
    }

    if let Some(ref cs_path) = opts.cs_out {
        ensure_parent(cs_path)?;
        let cs_code = generate_csharp_bindings(&assets, &opts.base_url);
        fs::write(cs_path, cs_code)
            .map_err(|e| format!("Failed writing Unity C# bindings '{}': {}", cs_path.display(), e))?;
    }

    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let summary = PackSummary {
        assets,
        elapsed_ms,
        passed,
        warned,
        failed,
    };

    if failed > 0 {
        return Err(format!(
            "QA Gate FAILED: {} asset(s) failed acoustic QA (clipping or silence). Fix and re-pack.",
            failed
        ));
    }
    if opts.strict && warned > 0 {
        return Err(format!(
            "QA Gate FAILED (--strict): {} asset(s) raised QA warnings.",
            warned
        ));
    }

    Ok(summary)
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn generate_typescript_bindings(assets: &[PackedAsset], base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let mut s = String::new();
    s.push_str("// Auto-generated by `sona pack` — zero-dependency typed Web Audio SFX pack.\n");
    s.push_str("// Re-run `sona pack` whenever .sona source files change.\n\n");

    s.push_str("export type SonaSoundId =\n");
    for (idx, a) in assets.iter().enumerate() {
        let sep = if idx + 1 == assets.len() { ";" } else { "" };
        s.push_str(&format!("  | \"{}\"{}\n", escape_str(&a.id), sep));
    }

    s.push_str("\nexport interface SonaAssetMeta {\n");
    s.push_str("  readonly file: string;\n");
    s.push_str("  readonly durationSec: number;\n");
    s.push_str("  readonly lufs: number;\n");
    s.push_str("  readonly peakDbfs: number;\n");
    s.push_str("}\n\n");

    s.push_str("export const SONA_MANIFEST: Record<SonaSoundId, SonaAssetMeta> = {\n");
    for a in assets {
        s.push_str(&format!(
            "  \"{}\": {{ file: \"{}\", durationSec: {:.3}, lufs: {:.1}, peakDbfs: {:.1} }},\n",
            escape_str(&a.id),
            escape_str(&a.wav_file),
            a.report.duration_sec,
            a.report.integrated_lufs,
            a.report.peak_dbfs
        ));
    }
    s.push_str("};\n\n");

    s.push_str(
        r#"export interface PlayOptions {
  volume?: number;
  pan?: number;
  rate?: number;
  loop?: boolean;
}

export class SonaAudioPack {
  private ctx: AudioContext | null = null;
  private buffers = new Map<SonaSoundId, AudioBuffer>();
  private readonly baseUrl: string;

  constructor(baseUrl: string = ""#,
    );
    s.push_str(&escape_str(base));
    s.push_str(
        r#"") {
    this.baseUrl = baseUrl.replace(/\/$/, "");
  }

  private ensureContext(): AudioContext {
    if (!this.ctx) {
      const AC = window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
      this.ctx = new AC();
    }
    if (this.ctx.state === "suspended") {
      void this.ctx.resume();
    }
    return this.ctx;
  }

  async preload(ids: SonaSoundId[] = Object.keys(SONA_MANIFEST) as SonaSoundId[]): Promise<void> {
    const ctx = this.ensureContext();
    await Promise.all(
      ids.map(async (id) => {
        if (this.buffers.has(id)) return;
        const url = `${this.baseUrl}/${SONA_MANIFEST[id].file}`;
        const res = await fetch(url);
        if (!res.ok) throw new Error(`Failed loading ${url} (${res.status})`);
        const decoded = await ctx.decodeAudioData(await res.arrayBuffer());
        this.buffers.set(id, decoded);
      })
    );
  }

  async play(id: SonaSoundId, opts: PlayOptions = {}): Promise<AudioBufferSourceNode> {
    const ctx = this.ensureContext();
    if (!this.buffers.has(id)) {
      await this.preload([id]);
    }
    const buf = this.buffers.get(id)!;
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.loop = Boolean(opts.loop);
    src.playbackRate.value = opts.rate ?? 1.0;

    const gain = ctx.createGain();
    gain.gain.value = opts.volume ?? 1.0;

    if (typeof opts.pan === "number" && typeof ctx.createStereoPanner === "function") {
      const panner = ctx.createStereoPanner();
      panner.pan.value = Math.max(-1, Math.min(1, opts.pan));
      src.connect(panner).connect(gain).connect(ctx.destination);
    } else {
      src.connect(gain).connect(ctx.destination);
    }
    src.start();
    return src;
  }
}
"#,
    );
    s
}

pub fn generate_gdscript_bindings(assets: &[PackedAsset], base_url: &str) -> String {
    let base = if base_url.starts_with("res://") {
        base_url.trim_end_matches('/').to_string()
    } else {
        format!("res://{}", base_url.trim_matches('/'))
    };
    let mut s = String::new();
    s.push_str("# Auto-generated by `sona pack` — Godot 4 typed procedural audio pack helper.\n");
    s.push_str("class_name SonaAudioPack\nextends Node\n\n");

    for a in assets {
        let const_name = to_screaming_snake(&a.id);
        s.push_str(&format!(
            "const {} := \"{}\"\n",
            const_name,
            escape_str(&a.id)
        ));
    }

    s.push_str("\nconst STREAMS := {\n");
    for a in assets {
        s.push_str(&format!(
            "\t\"{}\": preload(\"{}/{}\"),\n",
            escape_str(&a.id),
            escape_str(&base),
            escape_str(&a.wav_file)
        ));
    }
    s.push_str("}\n\n");
    s.push_str(
        r#"func play_sfx(id: String, volume_db: float = 0.0, pitch_scale: float = 1.0) -> AudioStreamPlayer:
	if not STREAMS.has(id):
		push_warning("Unknown sona sound id: " + id)
		return null
	var player := AudioStreamPlayer.new()
	player.stream = STREAMS[id]
	player.volume_db = volume_db
	player.pitch_scale = pitch_scale
	add_child(player)
	player.finished.connect(player.queue_free)
	player.play()
	return player
"#,
    );
    s
}

fn escape_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn generate_csharp_bindings(assets: &[PackedAsset], base_url: &str) -> String {
    let res_base = base_url.trim_matches('/');
    let mut s = String::new();
    s.push_str("// Auto-generated by `sona pack` — Unity C# typed procedural audio helper.\n");
    s.push_str("using System.Collections.Generic;\nusing UnityEngine;\n\n");
    s.push_str("public enum SonaSoundId\n{\n");
    for a in assets {
        s.push_str(&format!("    {},\n", to_pascal_case(&a.id)));
    }
    s.push_str("}\n\n");
    s.push_str("public static class SonaAudioPack\n{\n");
    s.push_str("    private static readonly Dictionary<SonaSoundId, string> ResourcePaths = new()\n    {\n");
    for a in assets {
        let path_no_ext = if res_base.is_empty() {
            a.id.clone()
        } else {
            format!("{}/{}", res_base, a.id)
        };
        s.push_str(&format!(
            "        {{ SonaSoundId.{}, \"{}\" }},\n",
            to_pascal_case(&a.id),
            escape_str(&path_no_ext)
        ));
    }
    s.push_str("    };\n\n");
    s.push_str("    private static readonly Dictionary<SonaSoundId, AudioClip> Cache = new();\n\n");
    s.push_str(
        r#"    public static AudioClip Load(SonaSoundId id)
    {
        if (!Cache.TryGetValue(id, out var clip))
        {
            clip = Resources.Load<AudioClip>(ResourcePaths[id]);
            if (clip != null) Cache[id] = clip;
        }
        return clip;
    }

    public static void PlayOneShot(AudioSource source, SonaSoundId id, float volumeScale = 1f)
    {
        var clip = Load(id);
        if (source != null && clip != null) source.PlayOneShot(clip, volumeScale);
    }
}
"#,
    );
    s
}

fn to_pascal_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            if cap {
                out.push(ch.to_ascii_uppercase());
                cap = false;
            } else {
                out.push(ch.to_ascii_lowercase());
            }
        } else {
            cap = true;
        }
    }
    if out.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        out.insert(0, '_');
    }
    out
}

fn to_screaming_snake(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    if out.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        out.insert(0, '_');
    }
    out
}
