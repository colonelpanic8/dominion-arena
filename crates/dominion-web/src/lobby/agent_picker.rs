//! Selects a house agent and its seat's runner strategy.

use super::who::{effort_title, supplements_title};
use dioxus::prelude::*;
use dominion_protocol::lobby::{
    AgentSelection, HouseModel, InferenceSpeed, LaunchOptions, RunnerStrategy, house_choice,
};

/// `models` without the agents `taken`, and without the models left with none.
pub fn without(models: &[HouseModel], taken: &[String]) -> Vec<HouseModel> {
    let taken: Vec<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    (models.iter())
        .filter_map(|m| {
            let mut m = m.clone();
            m.choices
                .retain(|c| !taken.contains(&c.agent.to_lowercase()));
            (!m.choices.is_empty()).then_some(m)
        })
        .collect()
}

/// A model select grouped by what runs them, and an effort select for a model that has
/// several. The strategy follows the selection when the new profile supports it.
#[component]
pub fn AgentPicker(
    models: Vec<HouseModel>,
    value: Option<AgentSelection>,
    none: Option<String>,
    #[props(default)] class: String,
    #[props(default)] action: String,
    #[props(default)] title: String,
    #[props(default)] disabled: bool,
    onpick: EventHandler<Option<AgentSelection>>,
) -> Element {
    let options = value
        .as_ref()
        .map(AgentSelection::options)
        .unwrap_or_default();
    let strategy = options.strategy;
    let picked = value.as_ref().and_then(|v| house_choice(&models, v.name()));
    let clock_aware = picked.is_some_and(|(_, c)| c.supports_clock_aware);
    let speed_choice = picked.filter(|(_, c)| !c.speeds.is_empty()).map(|(_, c)| {
        let default = match c.fast_mode {
            true => InferenceSpeed::Fast,
            false => InferenceSpeed::Standard,
        };
        let speeds: Vec<InferenceSpeed> = std::iter::once(InferenceSpeed::Standard)
            .chain(c.speeds.iter().copied())
            .collect();
        (c.agent.clone(), options.speed.unwrap_or(default), speeds)
    });
    let selected = value.as_ref().map(|v| v.name().to_owned());
    let current = picked.map(|(m, _)| (m.program.clone(), m.model.clone()));
    let mut programs: Vec<String> = vec![];
    for m in &models {
        if !programs.contains(&m.program) {
            programs.push(m.program.clone());
        }
    }
    let models_for_pick = models.clone();
    let efforts = picked.and_then(|(m, current)| {
        let has_effort = m.choices.iter().any(|c| c.effort.is_some());
        let choices: Vec<_> = m
            .choices
            .iter()
            .filter(|c| {
                !c.fast_mode
                    || c.speeds.is_empty()
                    || !m.choices.iter().any(|other| {
                        !other.fast_mode
                            && other.effort == c.effort
                            && other.supplements == c.supplements
                    })
            })
            .map(|c| {
                let mut label = c.effort.as_deref().map_or(c.agent.clone(), effort_title);
                if c.fast_mode && c.speeds.is_empty() {
                    label.push_str(" · Fast");
                }
                if let Some(s) = supplements_title(&c.supplements) {
                    label = format!("{label} · {s}");
                }
                let selected = if c.effort.is_some() {
                    c.effort == current.effort
                        && c.supplements == current.supplements
                        && (!current.speeds.is_empty() || c.fast_mode == current.fast_mode)
                } else {
                    c.agent == current.agent
                };
                (c.agent.clone(), label, selected)
            })
            .collect();
        (choices.len() > 1).then_some((has_effort, choices))
    });
    let models_for_effort = models.clone();
    let select = move |c: &dominion_protocol::lobby::HouseChoice| {
        AgentSelection::new(
            c.agent.clone(),
            LaunchOptions {
                strategy: if c.supports_clock_aware {
                    strategy
                } else {
                    RunnerStrategy::Classic
                },
                speed: options.speed.filter(|s| s.offered(&c.speeds)),
            },
        )
    };
    rsx! {
        select {
            class: "{class}",
            "data-action": "{action}",
            title: "{title}",
            disabled,
            onchange: move |e| {
                let v = e.value();
                let pick = v
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| models_for_pick.get(i))
                    .and_then(|m| m.default_choice())
                    .map(select);
                onpick.call(pick);
            },
            if let Some(none) = none {
                option { value: "", selected: picked.is_none(), "{none}" }
            } else if picked.is_none() {
                option { value: "", selected: true, disabled: true, "Choose a model" }
            }
            for program in programs {
                optgroup { key: "{program}", label: "{program}",
                    for (i, m) in models.iter().enumerate().filter(|(_, m)| m.program == program) {
                        {
                            let shown = m.choices.first().map_or_else(
                                || m.name.clone(),
                                |c| dominion_protocol::lobby::SeatAgent::from_house(m, c).model_title(),
                            );
                            rsx! {
                                option {
                                    key: "{i}",
                                    value: "{i}",
                                    selected: current.as_ref() == Some(&(m.program.clone(), m.model.clone())),
                                    "{shown}"
                                    if let Some(id) = &m.superseded_by {
                                        " (superseded by {dominion_protocol::lobby::format_model_id(id)})"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some((has_effort, efforts)) = efforts {
            select {
                class: "{class} lb-effort-select",
                "data-action": "pick-effort",
                title: if has_effort { "Reasoning effort" } else { "Variant" },
                disabled,
                onchange: move |e| onpick.call(house_choice(&models_for_effort, &e.value()).map(|(_, c)| select(c))),
                for (name, label, is_selected) in efforts {
                    option { key: "{name}", value: "{name}", selected: is_selected, "{label}" }
                }
            }
        }
        if let Some((agent, current, speeds)) = speed_choice {
            select {
                class: "{class} lb-effort-select",
                title: "Inference speed",
                aria_label: "Inference speed",
                "data-action": "pick-speed",
                disabled,
                onchange: {
                    let speeds = speeds.clone();
                    move |e: Event<FormData>| {
                        let speed = speeds.iter().copied().find(|s| s.label().to_lowercase() == e.value());
                        onpick.call(Some(AgentSelection::new(agent.clone(), LaunchOptions { speed, ..options })));
                    }
                },
                for speed in speeds.iter().copied() {
                    option { key: "{speed.label()}", value: "{speed.label().to_lowercase()}", selected: speed == current, "{speed.label()}" }
                }
            }
        }
        if clock_aware && let Some(agent) = selected {
            select {
                class: "{class} lb-effort-select",
                title: "Runner strategy",
                aria_label: "Runner strategy",
                "data-action": "pick-strategy",
                disabled,
                onchange: move |e| {
                    let strategy = if e.value() == "clock_aware" { RunnerStrategy::ClockAware } else { RunnerStrategy::Classic };
                    onpick.call(Some(AgentSelection::new(agent.clone(), LaunchOptions { strategy, ..options })));
                },
                option { value: "classic", selected: strategy.is_classic(), "Classic" }
                option { value: "clock_aware", selected: !strategy.is_classic(), "Clock-aware" }
            }
        }
    }
}
