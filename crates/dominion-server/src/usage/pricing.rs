//! T3 Code's usagePricing.ts convention: apply today's LiteLLM rates to the original
//! token categories. Keep the last good table if a refresh fails.
use dominion_protocol::lobby::InferenceSpeed;
use dominion_protocol::transcript::{ListCost, TokenUsage, TranscriptPage};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

#[derive(Default)]
pub(crate) struct PriceCache {
    /// When to fetch next, held during a fetch.
    due: Mutex<Option<Instant>>,
    tried: AtomicBool,
    current: Mutex<Arc<Prices>>,
}

#[derive(Default)]
pub(crate) struct Prices {
    models: HashMap<String, Rates>,
}

#[derive(Clone, Copy, PartialEq)]
struct Rates {
    standard: Rate,
    fast: Option<Rate>,
    ultrafast: Option<Rate>,
}

#[derive(Clone, Copy, PartialEq)]
struct Rate {
    input: f64,
    read: f64,
    write: f64,
    output: f64,
}

impl Rate {
    fn parse(entry: &Value, suffix: &str, base: Option<Self>) -> Option<Self> {
        let field = |key: &str| {
            entry[format!("{key}{suffix}")]
                .as_f64()
                .filter(|n| *n >= 0.0)
        };
        let input = field("input_cost_per_token")?;
        let fallback = base
            .filter(|b| b.input > 0.0)
            .map(|b| b.scale(input / b.input));
        Some(Self {
            input,
            output: field("output_cost_per_token")?,
            read: field("cache_read_input_token_cost")
                .unwrap_or_else(|| fallback.map_or(input, |b| b.read)),
            write: field("cache_creation_input_token_cost")
                .unwrap_or_else(|| fallback.map_or(input, |b| b.write)),
        })
    }

    fn scale(self, x: f64) -> Self {
        Self {
            input: self.input * x,
            read: self.read * x,
            write: self.write * x,
            output: self.output * x,
        }
    }
}

impl Rates {
    fn parse(entry: &Value) -> Option<Self> {
        let standard = Rate::parse(entry, "", None)?;
        let fast = entry["provider_specific_entry"]["fast"]
            .as_f64()
            .filter(|m| *m > 0.0)
            .map(|m| standard.scale(m))
            .or_else(|| Rate::parse(entry, "_priority", Some(standard)));
        Some(Self {
            standard,
            fast,
            ultrafast: Rate::parse(entry, "_ultrafast", Some(standard)),
        })
    }
}

// Use an unqualified model name only when the providers agree on its price.
fn aliases(models: &mut HashMap<String, Rates>) {
    let mut candidates = HashMap::new();
    for (key, &rate) in models.iter() {
        let Some((_, name)) = key.rsplit_once('/') else {
            continue;
        };
        if models.contains_key(name) {
            continue;
        }
        let candidate = candidates.entry(name.to_string()).or_insert(Some(rate));
        if let Some(other) = candidate {
            let fast = rate.fast.or(other.fast);
            let ultrafast = rate.ultrafast.or(other.ultrafast);
            if rate.standard != other.standard
                || fast != other.fast.or(rate.fast)
                || ultrafast != other.ultrafast.or(rate.ultrafast)
            {
                *candidate = None;
            } else {
                other.fast = fast;
                other.ultrafast = ultrafast;
            }
        }
    }
    models.extend(candidates.into_iter().filter_map(|(k, v)| Some((k, v?))));
}

fn fetch() -> Result<HashMap<String, Rates>, String> {
    let bytes = ureq::get(URL)
        .config()
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    let document: HashMap<String, Value> =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let mut models: HashMap<_, _> = document
        .into_iter()
        .filter_map(|(key, value)| Some((key.trim().to_ascii_lowercase(), Rates::parse(&value)?)))
        .collect();
    if models.is_empty() {
        return Err("no model prices".into());
    }
    aliases(&mut models);
    Ok(models)
}

impl Prices {
    fn estimate(&self, usage: &TokenUsage) -> Option<u64> {
        self.breakdown(usage).map(ListCost::total)
    }

    pub(crate) fn breakdown(&self, usage: &TokenUsage) -> Option<ListCost> {
        let name = usage.model.split('[').next()?.trim().to_ascii_lowercase();
        let key = match name.rsplit_once('-') {
            Some((base, "low" | "medium" | "high")) if name.starts_with("gemini-") => base,
            _ => &name,
        };
        if matches!(
            key,
            "opus" | "sonnet" | "haiku" | "fable" | "unknown" | "<synthetic>"
        ) {
            return None;
        }
        let rates = self.models.get(key)?;
        let rate = match usage.speed {
            InferenceSpeed::Fast => rates.fast,
            InferenceSpeed::Ultrafast => rates.ultrafast,
            InferenceSpeed::Standard => None,
        }
        .unwrap_or(rates.standard);
        // Round cumulative subtotals so the parts add up to the per-sample estimate.
        let micros = |usd: f64| (usd * 1e6).round() as u64;
        let fresh = usage.uncached as f64 * rate.input;
        let read = fresh + usage.cached as f64 * rate.read;
        let write = read + usage.written as f64 * rate.write;
        let output = usage.output as f64 * rate.output;
        let input = usage.uncached as f64 + usage.cached as f64 + usage.written as f64;
        Some(ListCost {
            fresh: micros(fresh),
            read: micros(read) - micros(fresh),
            write: micros(write) - micros(read),
            output: micros(write + output) - micros(write),
            without_cache: micros(input * rate.input + output),
        })
    }

    pub(crate) fn price(&self, page: &mut TranscriptPage) {
        for entry in &mut page.entries {
            for usage in &mut entry.activity.usage.samples {
                usage.estimated_micros = self.estimate(usage);
            }
        }
    }
}

impl PriceCache {
    pub fn snapshot(&self) -> Arc<Prices> {
        crate::hub::lock(&self.current).clone()
    }

    /// Whether a fetch has finished, even in failure.
    pub fn tried(&self) -> bool {
        self.tried.load(Ordering::Acquire)
    }

    /// Whether prices are due to be fetched and no fetch is under way.
    pub fn stale(&self) -> bool {
        self.due
            .try_lock()
            .is_ok_and(|due| due.is_none_or(|at| Instant::now() >= at))
    }

    /// Fetches the prices if they are due, after any fetch under way. Whether they changed.
    pub fn refresh(&self) -> bool {
        self.refresh_from(fetch)
    }

    fn refresh_from(&self, fetch: impl FnOnce() -> Result<HashMap<String, Rates>, String>) -> bool {
        let mut due = crate::hub::lock(&self.due);
        if due.is_some_and(|at| Instant::now() < at) {
            return false;
        }
        let (ttl, changed) = match fetch() {
            Ok(models) => {
                *crate::hub::lock(&self.current) = Arc::new(Prices { models });
                (24 * 60 * 60, true)
            }
            Err(error) => {
                eprintln!("dominion: loading model prices: {error}");
                (60, false)
            }
        };
        *due = Some(Instant::now() + Duration::from_secs(ttl));
        self.tried.store(true, Ordering::Release);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fetch_under_way_is_not_started_again() {
        let cache = PriceCache::default();
        assert!(cache.stale() && !cache.tried());
        assert!(cache.refresh_from(|| {
            assert!(!cache.stale() && !cache.tried());
            Ok(HashMap::new())
        }));
        assert!(!cache.stale() && cache.tried());
        assert!(!cache.refresh_from(|| panic!("fetched before it was due")));
        let failing = PriceCache::default();
        assert!(!failing.refresh_from(|| Err("offline".into())));
        assert!(failing.tried() && !failing.stale());
    }

    #[test]
    fn bare_aliases_require_agreement() {
        let rate = |input| {
            Rates::parse(&json!({"input_cost_per_token":input,"output_cost_per_token":0.01}))
                .unwrap()
        };
        let mut models = HashMap::from([
            ("a/gemini-test".into(), rate(0.001)),
            ("b/gemini-test".into(), rate(0.001)),
            ("a/different".into(), rate(0.001)),
            ("b/different".into(), rate(0.002)),
        ]);
        aliases(&mut models);
        assert!(models.contains_key("gemini-test"));
        assert!(!models.contains_key("different"));
    }

    #[test]
    fn charges_each_category_once_and_follows_the_reported_tier() {
        let mut prices = Prices::default();
        let mut entry = json!({
            "input_cost_per_token": 0.000002, "output_cost_per_token": 0.000010,
            "cache_read_input_token_cost": 0.000001, "cache_creation_input_token_cost": 0.000004,
            "input_cost_per_token_priority": 0.000004, "output_cost_per_token_priority": 0.000020
        });
        let mut sample = TokenUsage {
            model: "Example[1m]".into(),
            speed: InferenceSpeed::Fast,
            turn: None,
            player: None,
            uncached: 5,
            cached: 10,
            written: 2,
            output: 3,
            reasoning: 2,
            estimated_micros: None,
        };
        assert_eq!(prices.estimate(&sample), None);
        prices
            .models
            .insert("example".into(), Rates::parse(&entry).unwrap());
        assert_eq!(prices.estimate(&sample), Some(116));
        assert_eq!(
            prices.breakdown(&sample),
            Some(ListCost {
                fresh: 20,
                read: 20,
                write: 16,
                output: 60,
                without_cache: 128,
            })
        );
        entry["provider_specific_entry"] = json!({"fast":3});
        prices
            .models
            .insert("example".into(), Rates::parse(&entry).unwrap());
        assert_eq!(prices.estimate(&sample), Some(174));
        sample.speed = InferenceSpeed::Ultrafast;
        assert_eq!(prices.estimate(&sample), Some(58));
    }
}
