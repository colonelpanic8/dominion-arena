//! Fold provider reports into the position the player saw before choosing its moves.
use dominion_protocol::lobby::InferenceSpeed;
use dominion_protocol::transcript::{TokenUsage, Usage};
use serde_json::Value;

#[derive(Default)]
pub(crate) struct Tracker {
    model: String,
    speed: Option<InferenceSpeed>,
    turn: (Option<u32>, Option<u8>),
    current: Option<TokenUsage>,
    ready: Usage,
    claude: Option<Value>,
    reported: Option<u64>,
    last_step: Option<u64>,
    streamed_usage: bool,
}

impl Tracker {
    pub fn auxiliary(spec: &crate::runner::AgentSpec) -> Self {
        Self {
            model: spec.model.clone().unwrap_or_else(|| "unknown".into()),
            speed: Some(spec.speed()),
            ..Self::default()
        }
    }

    pub fn finish(&mut self) {
        self.flush();
        self.ready.reported_micros = self.reported.take();
    }

    pub fn position(&mut self, view: &Value) {
        let turn = &view["turn"];
        let next = (
            turn["number"].as_u64().and_then(|n| n.try_into().ok()),
            turn["player"].as_u64().and_then(|n| n.try_into().ok()),
        );
        if self.turn != next {
            self.flush();
            self.turn = next;
        }
    }

    fn flush(&mut self) {
        self.ready.samples.extend(self.current.take());
    }

    pub fn take(&mut self) -> Usage {
        std::mem::take(&mut self.ready)
    }

    pub fn record(&mut self, kind: &str, data: &Value) {
        match kind {
            "seat" => {
                let agent = &data["agent"];
                self.model = agent["model"].as_str().unwrap_or("unknown").into();
                self.speed = speed(agent)
                    .or_else(|| (agent["fast_mode"] == true).then_some(InferenceSpeed::Fast));
            }
            "direct_request" => {
                if let Some(model) = data["model"].as_str() {
                    self.model = model.into();
                }
                self.speed = speed(data);
            }
            "direct_usage" => self.add(data, false),
            "native_request" => {
                self.last_step = None;
                self.streamed_usage = false;
                if let Some(args) = data["arguments"].as_array()
                    && let Some(model) = args
                        .windows(2)
                        .find(|a| a[0] == "--model")
                        .and_then(|a| a[1].as_str())
                {
                    self.model = model.into();
                }
            }
            "native_event" => self.native(data),
            "seat_finished" => self.finish(),
            _ => {}
        }
    }

    fn native(&mut self, data: &Value) {
        match data["type"].as_str() {
            // A Codex CLI turn may play the entire game.
            Some("turn.completed") => self.add(&data["usage"], true),
            Some("stream_event") => {
                let event = &data["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        let message = &event["message"];
                        if let Some(model) = message["model"].as_str() {
                            self.model = model.into();
                        }
                        self.claude = Some(message["usage"].clone());
                    }
                    Some("message_delta") => {
                        if let Some(start) = &mut self.claude
                            && let Some(fields) = event["usage"].as_object()
                        {
                            for (key, value) in fields {
                                if !value.is_null() {
                                    start[key] = value.clone();
                                }
                            }
                        }
                    }
                    // Claude repeats partial usage on each assistant content block.
                    Some("message_stop") => {
                        if let Some(usage) = self.claude.take() {
                            self.add(&usage, false);
                        }
                    }
                    _ => {}
                }
            }
            Some("result") => {
                if !self.streamed_usage {
                    self.add(&data["usage"], true);
                }
                if let Some(cost) = data["total_cost_usd"].as_f64().filter(|v| *v >= 0.0) {
                    let micros = (cost * 1e6).round() as u64;
                    self.reported = Some(self.reported.unwrap_or_default().saturating_add(micros));
                }
            }
            _ if data["event"] == "result" && !self.streamed_usage => {
                self.add(&data["result"]["usage"], true);
            }
            _ if data["event"] == "step_update" => {
                let step = &data["step_update"];
                if step["state"] == "DONE"
                    && step["usage"].is_object()
                    && let Some(index) = step["step_index"].as_u64()
                    && self.last_step.is_none_or(|prev| index > prev)
                {
                    self.last_step = Some(index);
                    self.add(&step["usage"], false);
                }
            }
            _ => {}
        }
    }

    fn add(&mut self, usage: &Value, session: bool) {
        let count = |v: &Value| v.as_u64().unwrap_or_default();
        let input = count(&usage["input_tokens"]);
        let output = count(&usage["output_tokens"]);
        // OpenAI includes both cache categories in input. Claude and Antigravity
        // report fresh input separately.
        let details = &usage["input_tokens_details"];
        let read = count(&details["cached_tokens"])
            .max(count(&usage["cached_input_tokens"]))
            .min(input);
        let write = count(&details["cache_write_tokens"])
            .max(count(&usage["cache_write_input_tokens"]))
            .min(input - read);
        let uncached = input - read - write;
        let cached = read
            .max(count(&usage["cache_read_input_tokens"]))
            .max(count(&usage["cache_read_tokens"]));
        let written = write.max(count(&usage["cache_creation_input_tokens"]));
        let reasoning = count(&usage["output_tokens_details"]["reasoning_tokens"])
            .max(count(&usage["output_tokens_details"]["thinking_tokens"]))
            .max(count(&usage["reasoning_output_tokens"]))
            .max(count(&usage["thinking_tokens"]))
            .min(output);
        if (uncached | cached | written | output) == 0 || self.model == "<synthetic>" {
            return;
        }
        self.streamed_usage = true;
        let (turn, player) = if session { (None, None) } else { self.turn };
        let speed = speed(usage)
            .or(self.speed)
            .unwrap_or(InferenceSpeed::Standard);
        if self.current.as_ref().is_some_and(|c| {
            c.model != self.model || c.speed != speed || (c.turn, c.player) != (turn, player)
        }) {
            self.flush();
        }
        let total = self.current.get_or_insert_with(|| TokenUsage {
            model: self.model.clone(),
            speed,
            turn,
            player,
            uncached: 0,
            cached: 0,
            written: 0,
            output: 0,
            reasoning: 0,
            estimated_micros: None,
        });
        total.uncached += uncached;
        total.cached += cached;
        total.written += written;
        total.output += output;
        total.reasoning += reasoning;
    }
}

fn speed(data: &Value) -> Option<InferenceSpeed> {
    match data["speed"]
        .as_str()
        .or_else(|| data["service_tier"].as_str())?
    {
        "priority" | "fast" => Some(InferenceSpeed::Fast),
        "ultrafast" => Some(InferenceSpeed::Ultrafast),
        _ => Some(InferenceSpeed::Standard),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_turns_cover_the_session_and_include_both_cache_categories() {
        let mut tracker = Tracker::default();
        tracker.record("seat", &json!({"agent":{"speed":"fast"}}));
        tracker.record(
            "native_request",
            &json!({"arguments":["--model","resolved"]}),
        );
        tracker.position(&json!({"turn":{"number":12,"player":0}}));
        tracker.native(&json!({"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":800,"cache_write_input_tokens":50,"output_tokens":120,"reasoning_output_tokens":75}}));
        tracker.record("seat_finished", &Value::Null);
        let row = &tracker.take().samples[0];
        assert_eq!(row.model, "resolved");
        assert_eq!(row.speed, InferenceSpeed::Fast);
        assert_eq!(row.turn, None);
        assert_eq!(
            (
                row.uncached,
                row.cached,
                row.written,
                row.output,
                row.reasoning
            ),
            (150, 800, 50, 120, 75)
        );
    }

    #[test]
    fn claude_counts_the_final_delta_once_and_keeps_the_reported_cost() {
        let mut tracker = Tracker::default();
        let start = json!({"model":"claude-example","usage":{"speed":"fast","input_tokens":2,"cache_read_input_tokens":400,"cache_creation_input_tokens":200,"output_tokens":1}});
        let events = [
            json!({"type":"stream_event","event":{"type":"message_start","message":start}}),
            json!({"type":"assistant","message":start}),
            json!({"type":"assistant","message":start}),
            json!({"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":19,"output_tokens_details":{"thinking_tokens":10}}}}),
            json!({"type":"stream_event","event":{"type":"message_stop"}}),
            json!({"type":"result","total_cost_usd":0.375,"usage":{"output_tokens":19}}),
        ];
        for event in events {
            tracker.native(&event);
        }
        tracker.record("seat_finished", &Value::Null);
        let usage = tracker.take();
        assert_eq!(usage.reported_micros, Some(375000));
        let row = &usage.samples[0];
        assert_eq!(row.speed, InferenceSpeed::Fast);
        assert_eq!(
            (
                row.uncached,
                row.cached,
                row.written,
                row.output,
                row.reasoning
            ),
            (2, 400, 200, 19, 10)
        );
    }

    #[test]
    fn antigravity_counts_completed_steps_once_excluding_the_final_summary() {
        let mut tracker = Tracker::default();
        let usage = json!({"input_tokens":45,"cache_read_tokens":800,"output_tokens":20,"thinking_tokens":5});
        let event = json!({"event":"step_update","step_update":{"state":"DONE","step_index":3,"usage":usage}});
        tracker.native(&event);
        tracker.native(&event);
        tracker.native(&json!({"event":"result","result":{"usage":usage}}));
        tracker.record("seat_finished", &Value::Null);
        let row = &tracker.take().samples[0];
        assert_eq!(
            (row.uncached, row.cached, row.output, row.reasoning),
            (45, 800, 20, 5)
        );
    }
}
