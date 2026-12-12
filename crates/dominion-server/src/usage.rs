//! Per-turn transcript usage, list pricing, and direct agents' archive summaries.

mod pricing;
mod tracker;
pub(crate) use pricing::{PriceCache, Prices};
pub(crate) use tracker::Tracker;

use crate::archive::Archive;
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Tally {
    requests: u64,
    cached: u64,
    written: u64,
    fresh: u64,
    output: u64,
    peak: u64,
    last: u64,
    misses: u64,
    clears: u64,
}

impl Tally {
    /// One request: the input read from the cache, written to it and neither, and the
    /// output.
    pub(crate) fn request(&mut self, cached: u64, written: u64, fresh: u64, output: u64) {
        // A miss: the cache gave back under half of what the request before sent.
        if self.requests > 0 && cached * 2 < self.last {
            self.misses += 1;
        }
        self.requests += 1;
        self.cached += cached;
        self.written += written;
        self.fresh += fresh;
        self.output += output;
        self.last = cached + written + fresh;
        self.peak = self.peak.max(self.last);
    }

    /// Old game updates left the conversation.
    pub(crate) fn cleared(&mut self) {
        self.clears += 1;
    }

    fn summary(&self) -> Value {
        let input = self.cached + self.written + self.fresh;
        let percent = (self.cached * 1000).checked_div(input).unwrap_or(0) as f64 / 10.0;
        json!({
            "requests": self.requests,
            "input_tokens": input,
            "cached_tokens": self.cached,
            "cache_write_tokens": self.written,
            "output_tokens": self.output,
            "cached_percent": percent,
            "cache_misses": self.misses,
            "peak_context_tokens": self.peak,
            "clears": self.clears,
        })
    }

    /// Records the summary, however the game went.
    pub(crate) fn finish<T>(
        &self,
        archive: &mut Archive,
        played: Result<T, String>,
    ) -> Result<T, String> {
        let saved = archive.record("direct_summary", self.summary());
        let played = played?;
        saved?;
        Ok(played)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rewritten_conversation_is_a_miss_and_a_growing_one_is_not() {
        let mut tally = Tally::default();
        tally.request(0, 5_000, 10, 50);
        tally.request(5_000, 3_000, 2, 50);
        tally.request(8_000, 400, 2, 50);
        // The conversation changed near its start: only the system prompt is read.
        tally.request(2_000, 6_500, 2, 50);
        tally.cleared();
        let summary = tally.summary();
        assert_eq!(summary["requests"], 4);
        assert_eq!(summary["cache_misses"], 1);
        assert_eq!(summary["peak_context_tokens"], 8_502);
        assert_eq!(summary["cached_tokens"], 15_000);
        assert_eq!(summary["input_tokens"], 29_916);
        assert_eq!(summary["cached_percent"], 50.1);
        assert_eq!(summary["clears"], 1);
    }
}
