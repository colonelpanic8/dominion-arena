# The server's agent profiles, unless `services.dominion.agents.profiles` says otherwise.
# Each is an `[[agents]]` entry of the runner's settings (README "agents"). Their
# guidance comes from the playbook they start in, not from `instructions`.
# A profile's name is an account bound to the model and effort it first played: never
# point one at a new version (the server refuses it). A new version gets its own agents
# from ./catalogs.nix ("GPT-6.3-Astra High"), or a new profile with a new name.
[
  {
    name = "Opus High";
    program = "claude";
    model = "claude-opus-5-5";
    effort = "high";
  }
  # Opus with the playbook's Claude supplements; Opus High is its control.
  {
    name = "Opus Coached High";
    program = "claude";
    model = "claude-opus-5-5";
    effort = "high";
    playbook_supplements = ["claude" "opus"];
  }
  {
    name = "Fable High";
    program = "claude";
    model = "claude-fable-5-2";
    effort = "high";
  }
  # Fable with the playbook's Claude supplements; Fable High is its control.
  {
    name = "Fable Coached High";
    program = "claude";
    model = "claude-fable-5-2";
    effort = "high";
    playbook_supplements = ["claude" "fable"];
  }
  {
    name = "Sonnet High";
    program = "claude";
    model = "claude-sonnet-5-5";
    effort = "high";
  }
  {
    name = "Sol High";
    program = "openai";
    model = "gpt-6.2-sol";
    effort = "high";
  }
  {
    name = "Astra High";
    program = "openai";
    model = "gpt-6.2-astra";
    effort = "high";
  }
  {
    name = "Terra High";
    program = "openai";
    model = "gpt-6.1-terra";
    effort = "high";
  }
  {
    name = "Argon High";
    program = "antigravity";
    model = "gemini-4-argon-high";
  }
]
++ map (level: {
  name = "Astra ${level.name} Fast";
  program = "openai";
  model = "gpt-6.2-astra";
  effort = level.effort;
  fast_mode = true;
}) [
  {
    name = "Low";
    effort = "low";
  }
  {
    name = "Medium";
    effort = "medium";
  }
  {
    name = "High";
    effort = "high";
  }
  {
    name = "XHigh";
    effort = "xhigh";
  }
]
