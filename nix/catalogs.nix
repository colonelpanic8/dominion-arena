# The providers whose models the server's agents offer, unless
# `services.dominion.agents.catalogs` says otherwise. Each is a `[[catalogs]]` entry of the
# runner's settings (docs/agents.md, "Catalogs"): every model it lists that `models` allows and
# `exclude` doesn't, at each effort it has, is an agent named after them ("Opus 5.5 High").
# The profiles in ./agents.nix keep their names for the models and efforts they name.
[
  {
    program = "claude";
    models = ["claude-*"];
    exclude = ["claude-*-4-*" "claude-haiku-*"];
  }
  {
    program = "openai";
    exclude = ["gpt-5*" "gpt-4*" "gpt-3*" "o1*" "o3*" "o4*" "codex-*"];
  }
  {
    program = "antigravity";
    models = ["gemini-*"];
    exclude = ["gemini-2*" "gemini-3*" "gemini-pro-*"];
  }
]
