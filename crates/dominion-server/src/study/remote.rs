use super::spec::Plan;
use crate::{
    client::{CallError, Client},
    config::Config,
    t3,
};
use serde_json::{Value, json};
use std::time::Duration;

pub trait Remote {
    async fn call(&self, tool: &'static str, args: Value) -> Result<Value, CallError>;
    fn deadline(&self) -> Duration;
}

pub struct Live<'a> {
    arena: Option<(Client, dominion_protocol::lobby::House)>,
    t3: Option<(Client, &'a t3::Settings)>,
}

impl Remote for Live<'_> {
    async fn call(&self, tool: &'static str, args: Value) -> Result<Value, CallError> {
        let reply = match tool {
            "list_games" | "game_report" | "create_game" => {
                self.arena
                    .as_ref()
                    .ok_or_else(|| CallError::Lost("Arena unavailable".into()))?
                    .0
                    .call(tool, args)
                    .await?
            }
            _ => {
                let (client, settings) = self
                    .t3
                    .as_ref()
                    .ok_or_else(|| CallError::Lost("T3 unavailable".into()))?;
                client.call(tool, settings.scoped(args)).await?
            }
        };
        if !reply.ok {
            return Err(CallError::Refused(reply.text));
        }
        t3::structured(reply).map_err(CallError::Lost)
    }
    fn deadline(&self) -> Duration {
        Duration::from_secs(
            self.t3
                .as_ref()
                .and_then(|(_, s)| s.response_seconds)
                .unwrap_or(600)
                .into(),
        )
    }
}

impl<'a> Live<'a> {
    pub async fn connect(
        cfg: &'a Config,
        plan: &Plan,
        planning_only: bool,
    ) -> Result<Self, String> {
        if cfg.server().contains(['@', '?', '#']) {
            return Err("use a credential-free Arena endpoint".into());
        }
        let t3 = if plan.spec.researchers.values().any(|r| r.native.is_none()) {
            let settings = cfg
                .t3code
                .as_ref()
                .ok_or("configure [t3code] in the Dominion settings")?;
            if settings.response_seconds == Some(0) || settings.url.contains(['@', '?', '#']) {
                return Err(
                    "use a credential-free T3 endpoint and positive response_seconds".into(),
                );
            }
            Some((settings.connect().await?, settings))
        } else {
            None
        };
        let arena = if planning_only {
            None
        } else {
            Some(Self::arena(cfg, plan).await?)
        };
        Ok(Self { arena, t3 })
    }

    async fn arena(
        cfg: &Config,
        plan: &Plan,
    ) -> Result<(Client, dominion_protocol::lobby::House), String> {
        let env = plan
            .spec
            .token_env
            .as_deref()
            .unwrap_or("DOMINION_STUDY_TOKEN");
        let token = std::env::var(env)
            .ok()
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| format!("set {env} to an Arena session token"))?;
        let url = cfg.server();
        let base = url
            .trim_end_matches('/')
            .strip_suffix("/mcp")
            .ok_or("Arena URL must end in /mcp")?;
        let lobby = format!("{base}/api/lobby");
        let arena = Client::connect_authenticated(&url, Some(token.clone())).await?;
        let house = tokio::task::spawn_blocking(move || {
            let client: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(30)))
                .build()
                .into();
            let bytes = client
                .get(lobby)
                .header("Authorization", format!("Bearer {token}"))
                .call()
                .map_err(|e| e.to_string())?
                .body_mut()
                .with_config()
                .limit(16 * 1024 * 1024)
                .read_to_vec()
                .map_err(|e| e.to_string())?;
            #[derive(serde::Deserialize)]
            struct Lobby {
                house: dominion_protocol::lobby::House,
            }
            serde_json::from_slice::<Lobby>(&bytes)
                .map(|l| l.house)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        Ok((arena, house))
    }

    pub async fn check(&self, plan: &Plan) -> Result<Value, String> {
        for (id, r) in &plan.spec.researchers {
            if let Some(model) = r.native_model(true) {
                let temp = crate::bench::backend::scratch("study-check")?;
                crate::harness::process::Harness::new(&model.spec()?, &model.sandbox, temp.path())
                    .map_err(|e| format!("checking {id}: {e}"))?;
                continue;
            }
            let caps = self
                .call("orchestrator_capabilities", json!({"search":r.model}))
                .await
                .map_err(|e| e.to_string())?;
            if caps["runtimeMode"] != "full-access" {
                return Err("T3 MCP requires full access".into());
            }
            t3::validate_catalog(&caps, &r.provider_instance, &r.model, id, &r.options)?;
        }
        let Some((_, house)) = &self.arena else {
            return Ok(Value::Null);
        };
        let left = house
            .left
            .ok_or("Arena account cannot reserve agent seats")?;
        println!(
            "Arena agent allowance: {}",
            dominion_protocol::lobby::House::left_today(left)
        );
        let mut offered = serde_json::Map::new();
        let p = &plan.spec.participants;
        for name in p.play.iter().chain(&p.validate) {
            let model = house
                .models
                .iter()
                .find(|m| m.choices.iter().any(|c| &c.agent == name))
                .ok_or_else(|| format!("Arena does not offer {name}"))?;
            offered.insert(name.clone(), json!([model.program, model.model]));
        }
        Ok(json!(offered))
    }
}
