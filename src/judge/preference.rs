//! A profile stores observations, never a platform-specific fitted model.
//! Refit both scaling and weights for each held-out pair to avoid leakage.
use super::measure::Metrics;
use crate::json::Json;
use std::array::from_fn;

const N: usize = 13;
pub(super) type Features = [f64; N];
pub(super) const NAMES: [&str; N] = [
    "sharpness",
    "roughness",
    "fatigue_db",
    "sub_fraction",
    "box_fraction",
    "bass_fraction",
    "air_fraction",
    "mono_loss_db",
    "attack_ms",
    "attack_db",
    "tail_db",
    "spectral_motion",
    "ring_persistence",
];
// Scale floors keep quantization noise and near-constant features from
// dominating the model; also serve as tolerances for a one-WAV reference.
pub(super) const SCALE: Features = [0.45, 0.12, 6., 0.12, 0.15, 0.2, 0.12, 3., 35., 6., 9., 0.12, 0.25];

impl Metrics {
    pub(super) fn features(&self) -> Features {
        [
            self.sharpness,
            self.roughness,
            self.fatigue.clamp(-30., 30.),
            self.sub,
            self.boxy,
            self.bass,
            self.air,
            self.loss.into_iter().fold(0., f64::max).min(30.),
            self.attack_ms.min(500.),
            self.envelope[0] - self.envelope[1],
            self.envelope[2] - self.envelope[1],
            self.motion,
            self.ringing,
        ]
    }
}

pub(super) fn named(features: Features) -> Json {
    Json::obj(NAMES.into_iter().zip(features.map(Json::num)))
}

pub(super) fn parse_features(json: &Json) -> Result<Features, String> {
    let mut x = [0.; N];
    for (i, name) in NAMES.iter().enumerate() {
        x[i] = json
            .get(name)
            .and_then(Json::as_f64)
            .filter(|x| x.abs() <= 1000.)
            .ok_or_else(|| format!("Bad taste feature: {name}"))?;
    }
    Ok(x)
}

struct Pair {
    a: Features,
    b: Features,
    pick_a: bool,
}

#[derive(Default)]
pub struct Profile {
    pairs: Vec<Pair>,
}

impl Profile {
    pub fn parse(json: &Json) -> Result<Self, String> {
        let Some(Json::Array(pairs)) = json.get("pairs") else {
            return Err("Missing taste pairs".into());
        };
        if json.get("version").and_then(Json::as_f64) != Some(1.) {
            return Err("Unsupported taste profile version".into());
        }
        let mut profile = Profile::default();
        for p in pairs {
            let side = |s| parse_features(p.get(s).ok_or("Missing taste pair side")?);
            profile.record(
                side("a")?,
                side("b")?,
                p.get("pick").and_then(Json::as_str).unwrap_or(""),
            )?;
        }
        Ok(profile)
    }

    pub(super) fn record(&mut self, a: Features, b: Features, pick: &str) -> Result<(), String> {
        let pick_a = match pick {
            "a" => true,
            "b" => false,
            _ => return Err("Pick must be a or b".into()),
        };
        self.pairs.push(Pair { a, b, pick_a });
        Ok(())
    }

    pub fn to_json(&self) -> Json {
        Json::obj([
            ("version", Json::num(1.)),
            (
                "pairs",
                Json::arr(self.pairs.iter().map(|p| {
                    Json::obj([
                        ("a", named(p.a)),
                        ("b", named(p.b)),
                        ("pick", Json::str(if p.pick_a { "a" } else { "b" })),
                    ])
                })),
            ),
        ])
    }

    fn fit(&self, skip: Option<usize>) -> Model {
        let pairs = self
            .pairs
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != skip)
            .map(|(_, p)| p);
        let n = (self.pairs.len() - usize::from(skip.is_some())).max(1) as f64;
        let mut mean = [0.; N];
        for p in pairs.clone() {
            for (i, v) in mean.iter_mut().enumerate() {
                *v += (p.a[i] + p.b[i]) / (2. * n);
            }
        }
        let mut sd = [0.; N];
        for p in pairs.clone() {
            for (i, v) in sd.iter_mut().enumerate() {
                *v += ((p.a[i] - mean[i]).powi(2) + (p.b[i] - mean[i]).powi(2)) / (2. * n);
            }
        }
        let scale: Features = from_fn(|i| sd[i].sqrt().max(SCALE[i]));
        let mut model = Model {
            mean,
            scale,
            w: [0.; N],
        };
        let deltas: Vec<_> = pairs.map(|p| model.delta(p)).collect();
        // Maximize mean log σ(w·(winner−loser)) − λ ||w||²/2.
        // The Hessian is bounded by λ + E[||delta||²]/4.
        const LAMBDA: f64 = 0.12;
        let step = 1. / (LAMBDA + deltas.iter().map(|d| dot(d, d)).sum::<f64>() / (4. * n));
        for _ in 0..100 {
            let mut grad = model.w.map(|w| -LAMBDA * w);
            for d in &deltas {
                let residual = sigmoid(-dot(&model.w, d)) / n;
                for i in 0..N {
                    grad[i] += residual * d[i];
                }
            }
            for (w, g) in model.w.iter_mut().zip(grad) {
                *w += step * g;
            }
            if dot(&grad, &grad) < 1e-12 {
                break;
            }
        }
        model
    }

    pub fn statistics(&self) -> Json {
        let model = self.fit(None);
        let n = self.pairs.len();
        let accuracy = |loo: bool| {
            let sum: f64 = self
                .pairs
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let held_out;
                    let m = if loo {
                        held_out = self.fit(Some(i));
                        &held_out
                    } else {
                        &model
                    };
                    let margin = dot(&m.w, &m.delta(p));
                    if margin > 0. {
                        1.
                    } else if margin < 0. {
                        0.
                    } else {
                        0.5
                    }
                })
                .sum();
            Json::num(sum / n as f64)
        };
        Json::obj([
            ("pairs", Json::num(n as f64)),
            ("train_accuracy", accuracy(false)),
            (
                "leave_one_out_accuracy",
                if n >= 6 { accuracy(true) } else { Json::Null },
            ),
        ])
    }

    pub(super) fn predict(&self, x: Features) -> Result<(f64, Json), String> {
        if self.pairs.is_empty() {
            return Err("Record a taste pick first".into());
        }
        let m = self.fit(None);
        let terms: Features = from_fn(|i| m.w[i] * ((x[i] - m.mean[i]) / m.scale[i]).clamp(-5., 5.));
        let drivers = |sign: f64| {
            let mut ids: Vec<_> = (0..N).filter(|&i| terms[i] * sign > 1e-6).collect();
            ids.sort_by(|&i, &j| terms[j].abs().total_cmp(&terms[i].abs()));
            Json::arr(ids.into_iter().take(3).map(|i| {
                Json::obj([
                    ("feature", Json::str(NAMES[i])),
                    ("log_odds", Json::num(terms[i])),
                ])
            }))
        };
        Ok((
            100. * sigmoid(terms.iter().sum()),
            Json::obj([("positive", drivers(1.)), ("negative", drivers(-1.))]),
        ))
    }
}

struct Model {
    mean: Features,
    scale: Features,
    w: Features,
}

impl Model {
    fn delta(&self, p: &Pair) -> Features {
        let sign = if p.pick_a { 1. } else { -1. };
        from_fn(|i| sign * (p.a[i] - p.b[i]) / self.scale[i])
    }
}

fn dot(a: &Features, b: &Features) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn sigmoid(x: f64) -> f64 {
    1. / (1. + (-x).exp())
}

#[test]
fn bradley_terry_learns_both_orders_and_round_trips() {
    let mut profile = Profile::default();
    for i in 0..8 {
        let mut harsh = [0.; N];
        harsh[0] = 1. + i as f64 / 5.;
        if i % 2 == 0 {
            profile.record([0.; N], harsh, "a").unwrap();
        } else {
            profile.record(harsh, [0.; N], "b").unwrap();
        }
    }
    let profile = Profile::parse(&profile.to_json()).unwrap();
    assert_eq!(
        profile.statistics().get("leave_one_out_accuracy"),
        Some(&Json::num(1.))
    );
    assert!(profile.predict([0.; N]).unwrap().0 > 70.);
    assert!(profile.predict([2.; N]).unwrap().0 < 30.);
}
