//! The About tab: the build this page is and the build the server runs.

use super::{Fieldset, LobbyFrame, OptionRow, Tab};
use crate::api;
use crate::platform;
use dioxus::prelude::*;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

#[component]
pub fn AboutTab() -> Element {
    let server = use_resource(|| async { api::version().await });
    let page = env!("DOMINION_COMMIT");
    let source = REPOSITORY.trim_start_matches("https://");
    rsx! {
        LobbyFrame { tab: Tab::About,
            div { class: "lb-columns lb-about-page",
                div { class: "lb-column",
                    Fieldset { title: "Dominion Arena", class: "lb-about",
                        crate::app::Wordmark {}
                        p { class: "lb-note",
                            "Every Dominion card but Possession's, played by the current rules, "
                            "against people and agents."
                        }
                        OptionRow { label: "Source",
                            a { class: "lb-value lb-commit", href: REPOSITORY, target: "_blank", rel: "noopener",
                                "{source}"
                            }
                        }
                    }
                    Fieldset { title: "This page", class: "lb-about",
                        Build { commit: page, time: env!("DOMINION_COMMIT_TIME") }
                    }
                }
                div { class: "lb-column",
                    Fieldset { title: "Server", class: "lb-about",
                        match &*server.read() {
                            None => rsx! { p { class: "lb-note", "Asking the server…" } },
                            Some(Err(e)) => rsx! { p { class: "lb-error", role: "alert", "{e.message}" } },
                            Some(Ok(v)) => rsx! {
                                Build { commit: v.commit.clone(), time: v.commit_time.clone() }
                                OptionRow { label: "Running since",
                                    span { class: "lb-value", "{super::date(v.started)}" }
                                }
                                if v.commit != page {
                                    p { class: "lb-note",
                                        "This page is another build than the server's. "
                                        button {
                                            class: "lb-button lb-stone",
                                            onclick: |_| platform::run_js("location.reload()"),
                                            "Reload"
                                        }
                                    }
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// A build's commit, linked to the repository, and when it was made.
#[component]
fn Build(commit: String, time: String) -> Element {
    let hash = commit.trim_end_matches("-dirty");
    let short = &hash[..hash.len().min(10)];
    let modified = hash.len() < commit.len();
    let url = format!("{REPOSITORY}/commit/{hash}");
    rsx! {
        OptionRow { label: "Commit",
            if hash.is_empty() {
                span { class: "lb-value", "unknown" }
            } else {
                a { class: "lb-value lb-commit", href: "{url}", target: "_blank", rel: "noopener", title: "{hash}",
                    "{short}"
                }
            }
        }
        if modified {
            OptionRow { label: "Changes",
                span { class: "lb-value", "built with uncommitted changes" }
            }
        }
        if let Some(time) = commit_time(&time) {
            OptionRow { label: "Committed",
                span { class: "lb-value", "{time}" }
            }
        }
    }
}

/// `YYYYMMDDHHMMSS` (UTC) as `YYYY-MM-DD HH:MM UTC`.
fn commit_time(t: &str) -> Option<String> {
    if t.len() != 14 || !t.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!(
        "{}-{}-{} {}:{} UTC",
        &t[..4],
        &t[4..6],
        &t[6..8],
        &t[8..10],
        &t[10..12]
    ))
}
