//! Cloud providers the AI can use instead of the model on this computer, with what Settings
//! needs to guide someone through connecting one: the address, a sensible model to start with,
//! where to get a key and how to check it. Every one of them speaks the OpenAI chat API with
//! tool calls; listing models differs a little between them, which is handled here.
//!
//! Keys never appear in errors or logs: messages from providers are scrubbed of the key before
//! they are shown.

use crate::model::Endpoint;
use anyhow::{Result, anyhow, bail};

/// How a provider wants the key when listing models.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Auth {
    /// `Authorization: Bearer <key>` (the OpenAI way; most providers).
    Bearer,
    /// Anthropic's own API: `x-api-key` and `anthropic-version`.
    Anthropic,
    /// Sarvam: `api-subscription-key`, and the bearer header too.
    Sarvam,
}

/// How to check a key and find the models it can use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Listing {
    /// GET {url}/models with the key; a refused key is a 401 or 403.
    Models,
    /// OpenRouter: the model list is public, so the key is checked at {url}/key first.
    OpenRouter,
    /// No list endpoint: the key is checked with a one-word chat, and these are offered.
    Fixed(&'static [&'static str]),
}

/// What it takes to get a working key, so the list can say it before someone starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tag {
    /// A free tier works with no card.
    Free,
    /// Credit or a card is needed before the key does anything.
    Billing,
    /// Your own machine: no account.
    Own,
}

impl Tag {
    pub fn label(self) -> &'static str {
        match self {
            Tag::Free => "free tier",
            Tag::Billing => "needs billing",
            Tag::Own => "no account",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Base URL, before /chat/completions. Empty for "your own server".
    pub url: &'static str,
    /// The model to preselect when the provider lists it.
    pub model: &'static str,
    /// Others to prefer, in order, when `model` isn't listed (parts of model ids).
    pub prefer: &'static [&'static str],
    /// Where to make a key. Empty when no key is needed.
    pub keys: &'static str,
    /// One line about it.
    pub about: &'static str,
    pub auth: Auth,
    pub listing: Listing,
    pub tag: Tag,
    /// What a key starts with ("" when the provider doesn't say), to catch a bad paste early.
    pub prefix: &'static str,
    /// The numbered steps shown in the connect pane. A step may contain a full https:// address.
    pub steps: &'static [&'static str],
}

pub const PROVIDERS: [Provider; 12] = [
    Provider {
        id: "anthropic",
        name: "Anthropic (Claude)",
        url: "https://api.anthropic.com/v1",
        model: "claude-sonnet-5-5",
        prefer: &["claude-sonnet", "claude-opus"],
        keys: "https://platform.claude.com/settings/keys",
        about: "Claude models, through Anthropic's OpenAI-compatible API.",
        auth: Auth::Anthropic,
        listing: Listing::Models,
        tag: Tag::Billing,
        prefix: "sk-ant-",
        steps: &[
            "Sign up or sign in to the Claude Console at https://platform.claude.com",
            "Add credit under Settings, Billing. The key does nothing until the account has credit.",
            "Open https://platform.claude.com/settings/keys and click Create Key. Name it \"tripppin\".",
            "Copy the key (it starts with sk-ant-). It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "openai",
        name: "OpenAI",
        url: "https://api.openai.com/v1",
        model: "gpt-6.2-astra",
        prefer: &["gpt-6", "gpt-5"],
        keys: "https://platform.openai.com/api-keys",
        about: "GPT models. Pay as you go.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Billing,
        prefix: "sk-",
        steps: &[
            "Sign up or sign in at https://platform.openai.com",
            "Add credit at https://platform.openai.com/account/billing/overview (a card; a few dollars is plenty).",
            "Open https://platform.openai.com/api-keys and click Create new secret key.",
            "Copy the key (it starts with sk-). It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "gemini",
        name: "Google Gemini",
        url: "https://generativelanguage.googleapis.com/v1beta/openai",
        model: "gemini-3.8-flash",
        prefer: &["flash", "pro"],
        keys: "https://aistudio.google.com/apikey",
        about: "Gemini models. Has a free tier.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Free,
        prefix: "AIza",
        steps: &[
            "Sign in with a Google account at https://aistudio.google.com",
            "Open https://aistudio.google.com/apikey and click Create API key.",
            "Pick a Google Cloud project (or let it make one). No card is needed for the free tier.",
            "Copy the key (it starts with AIza).",
            "Paste it below and press test. The free tier has low rate limits.",
        ],
    },
    Provider {
        id: "openrouter",
        name: "OpenRouter",
        url: "https://openrouter.ai/api/v1",
        model: "openai/gpt-6-luna",
        prefer: &["anthropic/claude-sonnet", "openai/gpt"],
        keys: "https://openrouter.ai/settings/keys",
        about: "One key for models from many companies, some free.",
        auth: Auth::Bearer,
        listing: Listing::OpenRouter,
        tag: Tag::Free,
        prefix: "sk-or-",
        steps: &[
            "Sign up at https://openrouter.ai (Google or GitHub works).",
            "Open https://openrouter.ai/keys and click Create Key. Give it a name and, ideally, a credit limit.",
            "Models marked free work without credit; every other model needs credit added under Credits.",
            "Copy the key (it starts with sk-or-v1-).",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "huggingface",
        name: "Hugging Face",
        url: "https://router.huggingface.co/v1",
        model: "deepseek-ai/DeepSeek-V4.1-Flash",
        prefer: &["DeepSeek", "Qwen", "gpt-oss", "Llama"],
        keys: "https://huggingface.co/settings/tokens/new?tokenType=fineGrained",
        about: "Open models from many hosts through one token (Inference Providers).",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Free,
        prefix: "hf_",
        steps: &[
            "Sign up or sign in at https://huggingface.co",
            "Open https://huggingface.co/settings/tokens/new?tokenType=fineGrained",
            "Under permissions tick \"Make calls to Inference Providers\", name the token and create it.",
            "Copy the token (it starts with hf_). It is shown once.",
            "Paste it below and press test. Free accounts get a small monthly credit; after it, pay as you go.",
        ],
    },
    Provider {
        id: "groq",
        name: "Groq",
        url: "https://api.groq.com/openai/v1",
        model: "",
        prefer: &["gpt-oss-120b", "kimi-k2", "llama-3.3-70b", "qwen"],
        keys: "https://console.groq.com/keys",
        about: "Open models, very fast.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Free,
        prefix: "gsk_",
        steps: &[
            "Sign up or sign in at https://console.groq.com",
            "Open https://console.groq.com/keys and click Create API Key.",
            "Name it \"tripppin\" and copy the key (it starts with gsk_). It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "mistral",
        name: "Mistral",
        url: "https://api.mistral.ai/v1",
        model: "mistral-small-latest",
        prefer: &["mistral-medium", "mistral-large", "mistral-small"],
        keys: "https://console.mistral.ai/api-keys",
        about: "Mistral's own models, made in France.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Free,
        prefix: "",
        steps: &[
            "Sign up or sign in at https://console.mistral.ai and pick a plan (the free Experiment plan needs no card).",
            "Open https://console.mistral.ai/api-keys and click Create new key.",
            "Copy the key. It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "deepseek",
        name: "DeepSeek",
        url: "https://api.deepseek.com",
        model: "deepseek-flash",
        prefer: &["deepseek-chat", "deepseek-v4-pro"],
        keys: "https://platform.deepseek.com/api_keys",
        about: "DeepSeek models. Low prices.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Billing,
        prefix: "sk-",
        steps: &[
            "Sign up or sign in at https://platform.deepseek.com",
            "Top up your balance from the Top up page. A small amount lasts a long time.",
            "Open https://platform.deepseek.com/api_keys and click Create new API key.",
            "Copy the key (it starts with sk-). It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "xai",
        name: "xAI (Grok)",
        url: "https://api.x.ai/v1",
        model: "grok-4.7",
        prefer: &["grok-4", "grok"],
        keys: "https://console.x.ai",
        about: "Grok models.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Billing,
        prefix: "xai-",
        steps: &[
            "Sign up or sign in at https://console.x.ai",
            "Load credits on the account first. The API does not work without them.",
            "Open API Keys in the console (https://console.x.ai) and click Create API key.",
            "Copy the key (it starts with xai-). It is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "together",
        name: "Together AI",
        url: "https://api.together.ai/v1",
        model: "",
        prefer: &["Qwen", "DeepSeek", "Llama", "gpt-oss", "MiniMax"],
        keys: "https://api.together.ai/settings/projects/~current/api-keys",
        about: "Open models, many sizes.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Billing,
        prefix: "",
        steps: &[
            "Sign up or sign in at https://api.together.ai",
            "Add credit under Settings, Billing if the account has none.",
            "Open https://api.together.ai/settings/projects/~current/api-keys and create a key. Copy it right away; it is shown once.",
            "Paste it below and press test.",
        ],
    },
    Provider {
        id: "sarvam",
        name: "Sarvam AI",
        url: "https://api.sarvam.ai/v1",
        model: "sarvam-105b",
        prefer: &[],
        keys: "https://indus.sarvam.ai/key-management",
        about: "Made in India, strong in Indian languages.",
        auth: Auth::Sarvam,
        listing: Listing::Fixed(&["sarvam-105b", "sarvam-105b-conversations"]),
        tag: Tag::Free,
        prefix: "",
        steps: &[
            "Sign up or sign in at https://indus.sarvam.ai",
            "Open https://indus.sarvam.ai/key-management and create a key.",
            "Copy the key and paste it below, then press test.",
        ],
    },
    Provider {
        id: "own",
        name: "Any OpenAI-compatible URL",
        url: "",
        model: "",
        prefer: &[],
        keys: "",
        about: "llama.cpp, Ollama, LM Studio or vLLM on another machine. A key only if it wants one.",
        auth: Auth::Bearer,
        listing: Listing::Models,
        tag: Tag::Own,
        prefix: "",
        steps: &[
            "On the other machine start the server so it listens on the network (Ollama: OLLAMA_HOST=0.0.0.0, LM Studio: Serve on Local Network).",
            "Type its address below, ending in /v1. Ollama: http://<ip>:11434/v1  LM Studio: http://<ip>:1234/v1  llama.cpp: http://<ip>:8080/v1",
            "Leave the key empty unless the server wants one.",
            "Press test. Pick a model that can call tools, or the AI can't act.",
        ],
    },
];

/// Checks a pasted key before any request is made. The answer is one short sentence for the
/// pane; nothing here ever includes the key itself.
pub fn validate_key(p: &Provider, key: &str) -> Result<(), String> {
    let key = key.trim();
    if p.id == "own" && key.is_empty() {
        return Ok(());
    }
    if key.is_empty() {
        return Err(format!("Paste the key from {} first.", p.name));
    }
    if key.chars().any(char::is_whitespace) {
        return Err("The key has a space in it; paste just the key.".into());
    }
    if key.starts_with("http") {
        return Err("That looks like a web address, not a key.".into());
    }
    if !p.prefix.is_empty() && !key.starts_with(p.prefix) {
        return Err(format!("{} keys start with {}. Check that you copied the right thing.", p.name, p.prefix));
    }
    if key.len() < 16 {
        return Err("That's too short to be a key. Check that you copied all of it.".into());
    }
    Ok(())
}

/// Keys the person has connected, so switching between clouds needs no pasting. One file in the
/// config folder, readable by its owner only: `url<TAB>model<TAB>key` per line. Never logged.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub url: String,
    pub model: String,
    pub key: String,
    /// The chosen model's context in tokens; 0 when unknown.
    pub context: usize,
    pub max_output: usize,
    pub tools: Option<bool>,
    pub reasoning: Option<bool>,
}

fn saved_file() -> std::path::PathBuf {
    crate::paths::config_dir().join("cloud-keys")
}

pub fn parse_saved(text: &str) -> Vec<Saved> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (url, model, key) = (f.next()?, f.next()?, f.next()?);
            let context = f.next().and_then(|c| c.trim().parse().ok()).unwrap_or(0);
            let max_output = f.next().and_then(|c| c.trim().parse().ok()).unwrap_or(0);
            let tools = f.next().and_then(|c| crate::model::tri(c.trim()));
            let reasoning = f.next().and_then(|c| crate::model::tri(c.trim()));
            (!url.is_empty()).then(|| Saved {
                url: url.into(),
                model: model.into(),
                key: key.into(),
                context,
                max_output,
                tools,
                reasoning,
            })
        })
        .collect()
}

pub fn saved() -> Vec<Saved> {
    std::fs::read_to_string(saved_file()).map(|t| parse_saved(&t)).unwrap_or_default()
}

pub fn saved_for(url: &str) -> Option<Saved> {
    let url = url.trim_end_matches('/');
    saved().into_iter().find(|s| s.url == url)
}

pub fn save(e: &Endpoint) -> std::io::Result<()> {
    use std::io::Write;
    let mut all: Vec<Saved> = saved().into_iter().filter(|s| s.url != e.url).collect();
    all.push(Saved {
        url: e.url.clone(),
        model: e.model.clone(),
        key: e.key.clone(),
        context: e.context,
        max_output: e.max_output,
        tools: e.tools,
        reasoning: e.reasoning,
    });
    let file = saved_file();
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let text: String = all
        .iter()
        .map(|s| {
            let (t, r) = (crate::model::tri_word(s.tools), crate::model::tri_word(s.reasoning));
            format!("{}\t{}\t{}\t{}\t{}\t{t}\t{r}\n", s.url, s.model, s.key, s.context, s.max_output)
        })
        .collect();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(&file)?.write_all(text.as_bytes())?;
    crate::paths::private(&file);
    Ok(())
}

/// The provider an endpoint belongs to, by its address; "your own server" otherwise.
pub fn for_url(url: &str) -> &'static Provider {
    let url = url.trim_end_matches('/');
    PROVIDERS.iter().find(|p| !p.url.is_empty() && url == p.url).unwrap_or(&PROVIDERS[PROVIDERS.len() - 1])
}

pub fn by_id(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// A model a provider offers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteModel {
    /// What requests name it by.
    pub id: String,
    /// What the provider calls it, when it says; otherwise the id.
    pub name: String,
    /// Context window in tokens, when the provider says (0 when it doesn't).
    pub context: usize,
    /// US dollars per million tokens read and written, when the provider says.
    pub price_in: Option<f64>,
    pub price_out: Option<f64>,
    /// The most it may write in one reply, when the provider says (0 when not).
    pub max_output: usize,
    /// Whether the provider says it calls tools / reasons (`None`: it didn't say).
    pub tools: Option<bool>,
    pub reasoning: Option<bool>,
}

impl RemoteModel {
    /// "OUT 16K" style badges for the picker: context, output, tools, reasoning, price.
    pub fn badges(&self) -> Vec<String> {
        let mut b = Vec::new();
        if self.context > 0 {
            b.push(format!("CTX {}", self.context_label()));
        }
        if self.max_output > 0 {
            b.push(format!("OUT {}", context_label(self.max_output)));
        }
        if self.tools == Some(true) {
            b.push("TOOLS".into());
        }
        if self.reasoning == Some(true) {
            b.push("REASONING".into());
        }
        match (self.price_in, self.price_out) {
            (Some(i), Some(o)) if i == 0.0 && o == 0.0 => b.push("FREE".into()),
            (Some(i), _) => b.push(format!(
                "${}/M",
                if i >= 10.0 || i.fract() == 0.0 { format!("{i:.0}") } else { format!("{i:.2}") }
            )),
            _ => {}
        }
        b
    }

    /// Makes `e` use this model, with what the provider said it can do.
    pub fn apply(&self, e: &mut Endpoint) {
        e.model = self.id.clone();
        e.context = self.context;
        e.max_output = self.max_output;
        e.tools = self.tools;
        e.reasoning = self.reasoning;
    }

    pub fn is_free(&self) -> bool {
        self.price_in == Some(0.0) && self.price_out.unwrap_or(0.0) == 0.0
    }

    pub fn new(id: &str, name: &str) -> Self {
        RemoteModel { id: id.into(), name: name.into(), ..Default::default() }
    }

    /// "200K", "1M", or "" when unknown.
    pub fn context_label(&self) -> String {
        context_label(self.context)
    }

    /// "FREE" or "$3 / $15 PER M", or `None` when the provider gives no prices.
    pub fn price_label(&self) -> Option<String> {
        let (i, o) = (self.price_in?, self.price_out.unwrap_or(self.price_in?));
        if i == 0.0 && o == 0.0 {
            return Some("free".into());
        }
        let n = |v: f64| if v >= 10.0 || v.fract() == 0.0 { format!("{v:.0}") } else { format!("{v:.2}") };
        Some(format!("${} / ${} per M", n(i), n(o)))
    }
}

/// Tokens as a short word: 8192 is "8K", 200000 is "200K", 1000000 is "1M".
pub fn context_label(tokens: usize) -> String {
    match tokens {
        0 => String::new(),
        t if t >= 1_000_000 => format!("{}M", (t as f64 / 1_000_000.0 * 10.0).round() / 10.0),
        t => format!("{}K", (t + 500) / 1000),
    }
}

/// LAST RESORT, a guess: what a model's context is taken to be when its provider's list doesn't
/// say (OpenAI's has no limits at all). Anything the provider reports wins over this, and a
/// model whose context came from here is marked `Source::Assumed`. Known providers get what
/// their models usually have, the big clouds 128K, and your own server 32K (it may be running
/// something small).
pub fn fallback_context(url: &str) -> usize {
    match for_url(url).id {
        "anthropic" => 200_000,
        "gemini" => 1_000_000,
        "openai" | "openrouter" | "huggingface" | "groq" | "mistral" | "deepseek" | "xai" | "together" => 131_072,
        _ => 32_768,
    }
}

const CACHE_SECS: u64 = 4 * 3600;

fn cache_file(p: &Provider) -> std::path::PathBuf {
    crate::paths::cache_dir().join(format!("models-{}.json", p.id))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn cache_json(models: &[RemoteModel], at: u64) -> String {
    let list: Vec<_> = models
        .iter()
        .map(|m| {
            serde_json::json!({
                "id": m.id, "name": m.name, "context": m.context, "in": m.price_in, "out": m.price_out,
                "max_output": m.max_output, "tools": m.tools, "reasoning": m.reasoning
            })
        })
        .collect();
    serde_json::json!({ "at": at, "models": list }).to_string()
}

/// Models from a cache file's text, when it is younger than `max_age` seconds at `now`.
fn cache_parse(text: &str, now: u64, max_age: u64) -> Option<Vec<RemoteModel>> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    if now.saturating_sub(v.get("at")?.as_u64()?) > max_age {
        return None;
    }
    let models: Vec<RemoteModel> = v
        .get("models")?
        .as_array()?
        .iter()
        .filter_map(|m| {
            Some(RemoteModel {
                id: m.get("id")?.as_str()?.into(),
                name: m.get("name")?.as_str()?.into(),
                context: m.get("context").and_then(|c| c.as_u64()).unwrap_or(0) as usize,
                price_in: m.get("in").and_then(|c| c.as_f64()),
                price_out: m.get("out").and_then(|c| c.as_f64()),
                max_output: m.get("max_output").and_then(|c| c.as_u64()).unwrap_or(0) as usize,
                tools: m.get("tools").and_then(|c| c.as_bool()),
                reasoning: m.get("reasoning").and_then(|c| c.as_bool()),
            })
        })
        .collect();
    (!models.is_empty()).then_some(models)
}

fn cache_write(p: &Provider, models: &[RemoteModel]) {
    if p.id == "own" || models.is_empty() {
        return;
    }
    let file = cache_file(p);
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(file, cache_json(models, now_secs()));
}

/// The provider's models: from the cache when it is a few hours old at most (unless `fresh`),
/// otherwise asked for (and cached). `true` in the answer means it came from the cache.
pub fn list_models_cached(e: &Endpoint, fresh: bool) -> Result<(Vec<RemoteModel>, bool)> {
    let p = for_url(&e.url);
    if !fresh
        && p.id != "own"
        && let Some(m) =
            std::fs::read_to_string(cache_file(p)).ok().and_then(|t| cache_parse(&t, now_secs(), CACHE_SECS))
    {
        return Ok((m, true));
    }
    Ok((list_models(e)?, false))
}

/// Checks the key and lists the chat models it can use, sorted by id. Errors say plainly what
/// went wrong: a refused key, no network, or the provider's own message.
pub fn list_models(e: &Endpoint) -> Result<Vec<RemoteModel>> {
    let p = for_url(&e.url);
    if p.id != "own" && e.key.trim().is_empty() {
        bail!("Paste the key from {} first.", p.name);
    }
    // A context the provider didn't give stays 0 (unknown): the harness then falls back to
    // `fallback_context` and treats it as assumed, rather than showing a guess as a fact.
    let fill = |m: Vec<RemoteModel>| {
        cache_write(p, &m);
        m
    };
    match p.listing {
        Listing::Models => {
            let suffix = if p.auth == Auth::Anthropic { "/models?limit=1000" } else { "/models" };
            let text = get(e, p.auth, &format!("{}{suffix}", e.url))?;
            Ok(fill(parse_models(&text)))
        }
        Listing::OpenRouter => {
            get(e, p.auth, &format!("{}/key", e.url))?;
            let text = get(e, p.auth, &format!("{}/models", e.url))?;
            Ok(fill(parse_models(&text)))
        }
        Listing::Fixed(ids) => {
            let check = Endpoint { model: ids.first().copied().unwrap_or(p.model).to_string(), ..e.clone() };
            crate::model::test_endpoint(&check).map_err(|err| friendly_test_error(&err.to_string(), &e.key))?;
            Ok(ids.iter().map(|id| RemoteModel::new(id, id)).collect())
        }
    }
}

/// The ids only (kept for callers that just need names).
pub fn models(e: &Endpoint) -> Result<Vec<String>> {
    Ok(list_models(e)?.into_iter().map(|m| m.id).collect())
}

/// Which model to preselect: the provider's usual one if listed, then its preferred families
/// (the newest-looking id of the first family found), then the first in the list.
pub fn default_model(p: &Provider, models: &[RemoteModel]) -> Option<usize> {
    if models.is_empty() {
        return None;
    }
    if let Some(i) = models.iter().position(|m| !p.model.is_empty() && m.id == p.model) {
        return Some(i);
    }
    for want in p.prefer {
        let best = models
            .iter()
            .enumerate()
            .filter(|(_, m)| m.id.contains(want))
            // Prefer plain ids over dated or preview ones, then the greatest (usually newest) id.
            .max_by_key(|(_, m)| (!m.id.contains("preview") && !m.id.contains("mini"), m.id.clone()));
        if let Some((i, _)) = best {
            return Some(i);
        }
    }
    Some(0)
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url)
}

fn get(e: &Endpoint, auth: Auth, url: &str) -> Result<String> {
    let mut req = crate::model::quick_agent().get(url).config().http_status_as_error(false).build();
    let key = e.key.trim();
    if !key.is_empty() {
        match auth {
            Auth::Bearer => req = req.header("Authorization", &format!("Bearer {key}")),
            Auth::Anthropic => {
                req = req.header("x-api-key", key).header("anthropic-version", "2023-06-01");
            }
            Auth::Sarvam => {
                req = req.header("api-subscription-key", key).header("Authorization", &format!("Bearer {key}"));
            }
        }
    }
    let mut resp = req.call().map_err(|_| {
        anyhow!("Couldn't reach {}. Check that this computer is online and the address is right.", host(&e.url))
    })?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().unwrap_or_default();
    if status == 200 {
        return Ok(text);
    }
    Err(status_error(status, &text, key))
}

/// A plain sentence for a provider's error answer. The key is scrubbed from anything it says.
pub fn status_error(status: u16, body: &str, key: &str) -> anyhow::Error {
    match status {
        401 | 403 => anyhow!("The provider turned the key down. Check that you copied all of it."),
        402 => anyhow!("The provider says the account has no credit left."),
        404 => anyhow!("The server doesn't list its models. Type the model name instead."),
        429 => anyhow!("Too many requests, or the account is out of credit. Try again in a minute."),
        _ => {
            let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
            let err = v.get("error").unwrap_or(&v);
            let message =
                err.get("message").or_else(|| err.as_str().map(|_| err)).and_then(|m| m.as_str()).unwrap_or("").trim();
            let message = scrub(message, key);
            let message: String = message.chars().take(200).collect();
            if message.is_empty() {
                anyhow!("The provider answered with an error ({status}).")
            } else {
                anyhow!("The provider answered with an error ({status}): {message}")
            }
        }
    }
}

pub fn friendly_test_error(message: &str, key: &str) -> anyhow::Error {
    let m = scrub(message, key);
    if m.contains("turned the key down") {
        anyhow!("The provider turned the key down. Check that you copied all of it.")
    } else if m.contains("couldn't reach") {
        anyhow!("Couldn't reach the provider. Check that this computer is online.")
    } else {
        anyhow!("{}", sentence(&m))
    }
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Removes the key (and any long run of it) from text that might be shown.
fn scrub(text: &str, key: &str) -> String {
    let key = key.trim();
    if key.len() < 6 { text.to_string() } else { text.replace(key, "…") }
}

/// The chat models in a provider's list, sorted. Embedding, audio, image and moderation models
/// are left out, as are models a provider marks inactive (Groq) or without tool calls
/// (OpenRouter's `supported_parameters`).
pub fn parse_models(json: &str) -> Vec<RemoteModel> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let list = v.get("data").or_else(|| v.get("models")).unwrap_or(&v).as_array().cloned().unwrap_or_default();
    let skip = [
        "embed",
        "whisper",
        "tts",
        "dall-e",
        "image",
        "moderation",
        "audio",
        "transcribe",
        "realtime",
        "guard",
        "babbage",
        "davinci",
        "sora",
        "imagen",
        "veo",
        "aqa",
        "ocr",
        "rerank",
        "flux",
    ];
    let mut models: Vec<RemoteModel> = list
        .iter()
        .filter(|m| m.get("active").and_then(|a| a.as_bool()) != Some(false))
        // Together and others say what kind of model it is.
        .filter(|m| {
            m.get("type")
                .and_then(|t| t.as_str())
                .is_none_or(|t| matches!(t, "chat" | "language" | "model" | "code" | "text"))
        })
        .filter(|m| {
            m.get("supported_parameters")
                .and_then(|s| s.as_array())
                .is_none_or(|s| s.iter().any(|p| p.as_str() == Some("tools")))
        })
        .filter_map(|m| {
            let id = m.get("id").or_else(|| m.get("name")).and_then(|i| i.as_str())?;
            // Gemini lists "models/gemini-…"; requests take the bare id.
            let id = id.trim_start_matches("models/").to_string();
            let name = m
                .get("display_name")
                .or_else(|| m.get("displayName"))
                .or_else(|| m.get("name").filter(|_| m.get("id").is_some()))
                .and_then(|n| n.as_str())
                .filter(|n| !n.is_empty() && !n.starts_with("models/"))
                .map_or_else(|| id.clone(), str::to_string);
            let context =
                ["context_length", "context_window", "max_context_length", "inputTokenLimit", "max_input_tokens"]
                    .iter()
                    .find_map(|k| m.get(k).and_then(|c| c.as_u64()))
                    .or_else(|| m.pointer("/top_provider/context_length").and_then(|c| c.as_u64()))
                    .unwrap_or(0) as usize;
            // OpenRouter prices a token as a string of dollars; Together prices a million.
            let num = |v: Option<&serde_json::Value>| {
                v.and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            };
            let (price_in, price_out) = if let Some(pr) = m.get("pricing") {
                match (num(pr.get("prompt")), num(pr.get("completion"))) {
                    (Some(i), o) => (Some(i * 1e6), o.map(|o| o * 1e6)),
                    _ => (num(pr.get("input")), num(pr.get("output"))),
                }
            } else {
                (None, None)
            };
            let price_in = price_in.map(|v| (v * 1e4).round() / 1e4).filter(|v| *v >= 0.0);
            let price_out = price_out.map(|v| (v * 1e4).round() / 1e4).filter(|v| *v >= 0.0);
            let max_output = ["max_completion_tokens", "outputTokenLimit", "max_output_tokens", "max_tokens"]
                .iter()
                .find_map(|k| m.get(k).and_then(|c| c.as_u64()))
                .or_else(|| m.pointer("/top_provider/max_completion_tokens").and_then(|c| c.as_u64()))
                .unwrap_or(0) as usize;
            // What the model can do, where the list says: OpenRouter's `supported_parameters`,
            // Mistral's `capabilities`, Gemini's and Anthropic's thinking flags.
            let params = m.get("supported_parameters").and_then(|s| s.as_array());
            let has = |names: &[&str]| params.map(|s| s.iter().any(|p| names.contains(&p.as_str().unwrap_or(""))));
            let tools =
                has(&["tools"]).or_else(|| m.pointer("/capabilities/function_calling").and_then(|b| b.as_bool()));
            let reasoning = has(&["reasoning", "include_reasoning", "reasoning_effort"])
                .or_else(|| m.get("thinking").and_then(|b| b.as_bool()))
                .or_else(|| m.pointer("/capabilities/thinking/supported").and_then(|b| b.as_bool()));
            Some(RemoteModel { id, name, context, price_in, price_out, max_output, tools, reasoning })
        })
        .filter(|m| !skip.iter().any(|s| m.id.to_lowercase().contains(s)))
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    models
}

/// Makes `m` the model in use on the provider at `url` (its key must already be saved), keeping
/// its context so the memory budget follows it. Applies to the next message.
pub fn use_model(url: &str, m: &RemoteModel) -> Result<Endpoint> {
    let saved = saved_for(url).ok_or_else(|| anyhow!("There's no saved key for that provider yet."))?;
    // An unknown context stays 0 so the harness knows it is guessing (`Endpoint::caps`).
    let e = Endpoint {
        url: saved.url,
        model: m.id.clone(),
        key: saved.key,
        context: m.context,
        max_output: m.max_output,
        tools: m.tools,
        reasoning: m.reasoning,
    };
    crate::model::set_endpoint(Some(&e))?;
    save(&e)?;
    Ok(e)
}

/// Models whose id or name contains every word of `query`, ignoring case.
pub fn search<'a>(models: &'a [RemoteModel], query: &str) -> Vec<&'a RemoteModel> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    models
        .iter()
        .filter(|m| {
            let hay = format!("{} {}", m.id, m.name).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(models: &[RemoteModel]) -> Vec<&str> {
        models.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn knows_providers_by_address() {
        assert_eq!(for_url("https://api.deepseek.com/").id, "deepseek");
        assert_eq!(for_url("https://api.sarvam.ai/v1").id, "sarvam");
        assert_eq!(for_url("http://192.168.1.5:8080/v1").id, "own");
        assert!(PROVIDERS.iter().all(|p| p.id == "own" || p.url.starts_with("https://")));
        assert_eq!(by_id("anthropic").map(|p| p.auth), Some(Auth::Anthropic));
    }

    #[test]
    fn lists_chat_models_only() {
        let json = r#"{"data":[{"id":"gpt-6-luna"},{"id":"text-embedding-3-small"},{"id":"whisper-1"},{"id":"gpt-6.1-terra"}]}"#;
        assert_eq!(ids(&parse_models(json)), ["gpt-6-luna", "gpt-6.1-terra"]);
        let gemini = r#"{"object":"list","data":[{"id":"models/gemini-3.8-flash","display_name":"Gemini 3.8 Flash"},{"id":"models/gemini-embedding-001"}]}"#;
        let g = parse_models(gemini);
        assert_eq!(ids(&g), ["gemini-3.8-flash"]);
        assert_eq!(g[0].name, "Gemini 3.8 Flash");
        assert!(parse_models("nope").is_empty());
    }

    #[test]
    fn reads_each_providers_shape() {
        let anthropic = r#"{"data":[{"type":"model","id":"claude-sonnet-5-5","display_name":"Claude Sonnet 5.5","created_at":"2026-09-01T00:00:00Z"}],"has_more":false}"#;
        assert_eq!(parse_models(anthropic)[0].name, "Claude Sonnet 5.5");
        let groq = r#"{"data":[{"id":"llama-3.3-70b-versatile","active":true},{"id":"old-model","active":false},{"id":"whisper-large-v3"}]}"#;
        assert_eq!(ids(&parse_models(groq)), ["llama-3.3-70b-versatile"]);
        let openrouter = r#"{"data":[{"id":"openai/gpt-6-luna","name":"OpenAI: GPT-6 Luna","supported_parameters":["tools","temperature"]},{"id":"some/model","name":"No tools","supported_parameters":["temperature"]}]}"#;
        let o = parse_models(openrouter);
        assert_eq!(ids(&o), ["openai/gpt-6-luna"]);
        assert_eq!(o[0].name, "OpenAI: GPT-6 Luna");
    }

    #[test]
    fn picks_a_sensible_default() {
        let m = |ids: &[&str]| ids.iter().map(|i| RemoteModel::new(i, i)).collect();
        let openai: Vec<RemoteModel> = m(&["gpt-4o", "gpt-6.2-astra", "o9"]);
        assert_eq!(default_model(by_id("openai").unwrap(), &openai), Some(1));
        let groq: Vec<RemoteModel> = m(&["gemma2-9b-it", "llama-3.3-70b-versatile", "qwen-3-32b"]);
        assert_eq!(default_model(by_id("groq").unwrap(), &groq), Some(1));
        let other: Vec<RemoteModel> = m(&["a", "b"]);
        assert_eq!(default_model(by_id("own").unwrap(), &other), Some(0));
        assert_eq!(default_model(by_id("own").unwrap(), &[]), None);
    }

    #[test]
    fn errors_never_show_the_key() {
        let key = "sk-secret-123456";
        let body = r#"{"error":{"message":"bad things happened with sk-secret-123456"}}"#;
        let e = status_error(500, body, key).to_string();
        assert!(!e.contains(key), "{e}");
        assert!(status_error(401, "", key).to_string().contains("turned the key down"));
    }

    #[test]
    fn every_provider_can_be_set_up_from_the_pane() {
        let mut ids = std::collections::HashSet::new();
        for p in PROVIDERS {
            assert!(ids.insert(p.id), "duplicate {}", p.id);
            assert!(!p.name.is_empty() && !p.about.is_empty());
            assert!(p.steps.len() >= 3, "{} needs steps", p.id);
            if p.id == "own" {
                assert!(p.url.is_empty() && p.steps.iter().any(|s| s.contains("/v1")));
                continue;
            }
            assert!(p.url.starts_with("https://"), "{}", p.id);
            assert!(!p.url.ends_with('/'), "{}", p.id);
            assert!(p.keys.starts_with("https://"), "{} needs the key page", p.id);
            let host = p.keys.split('/').nth(2).unwrap();
            assert!(p.steps.iter().any(|s| s.contains(host)), "{}: the steps never show {host}", p.id);
            let usable = !p.model.is_empty() || !p.prefer.is_empty() || matches!(p.listing, Listing::Fixed(_));
            assert!(usable, "{} has no default model", p.id);
        }
        for id in [
            "anthropic",
            "openai",
            "gemini",
            "openrouter",
            "huggingface",
            "groq",
            "mistral",
            "deepseek",
            "xai",
            "together",
            "own",
        ] {
            assert!(by_id(id).is_some(), "{id}");
        }
    }

    #[test]
    fn checks_a_pasted_key() {
        let a = by_id("anthropic").unwrap();
        assert!(validate_key(a, "").unwrap_err().contains("Paste"));
        assert!(validate_key(a, "sk-proj-abcdefghijklmnop").unwrap_err().contains("sk-ant-"));
        assert!(validate_key(a, "sk-ant-abc def-ghijklmnop").unwrap_err().contains("space"));
        assert!(validate_key(a, "https://platform.claude.com/settings/keys").unwrap_err().contains("address"));
        assert!(validate_key(a, "sk-ant-short").unwrap_err().contains("short"));
        assert!(validate_key(a, "  sk-ant-api03-abcdefghijklmnop \n").is_ok());
        assert!(validate_key(by_id("huggingface").unwrap(), "hf_abcdefghijklmnopqrst").is_ok());
        assert!(validate_key(by_id("own").unwrap(), "").is_ok());
        assert!(validate_key(by_id("groq").unwrap(), "gsk_abcdefghijklmnopqrst").is_ok());
    }

    #[test]
    fn saved_keys_parse() {
        let s = parse_saved("https://api.x.ai/v1\tgrok-4.7\txai-abc\nbroken line\n");
        assert_eq!(
            s,
            vec![Saved {
                url: "https://api.x.ai/v1".into(),
                model: "grok-4.7".into(),
                key: "xai-abc".into(),
                context: 0,
                max_output: 0,
                tools: None,
                reasoning: None,
            }]
        );
        let s = parse_saved("https://x/v1\tm\tk\t200000\t16384\tyes\tno\n");
        assert_eq!((s[0].max_output, s[0].tools, s[0].reasoning), (16384, Some(true), Some(false)));
    }

    #[test]
    fn reads_what_each_list_says_a_model_can_do() {
        let openrouter = r#"{"data":[{"id":"a/think","context_length":200000,"top_provider":{"context_length":200000,"max_completion_tokens":16384},"supported_parameters":["tools","reasoning","include_reasoning"],"pricing":{"prompt":"0.0000003","completion":"0.000001"}},{"id":"a/plain","context_length":32768,"supported_parameters":["tools","temperature"]}]}"#;
        let m = parse_models(openrouter);
        let t = m.iter().find(|m| m.id == "a/think").unwrap();
        assert_eq!((t.max_output, t.tools, t.reasoning), (16_384, Some(true), Some(true)));
        assert_eq!(t.badges(), ["CTX 200K", "OUT 16K", "TOOLS", "REASONING", "$0.30/M"]);
        let p = m.iter().find(|m| m.id == "a/plain").unwrap();
        assert_eq!((p.max_output, p.tools, p.reasoning), (0, Some(true), Some(false)));
        let gemini = r#"{"models":[{"name":"models/gemini-3.8-pro","inputTokenLimit":1048576,"outputTokenLimit":65536,"thinking":true}]}"#;
        let g = &parse_models(gemini)[0];
        assert_eq!((g.context, g.max_output, g.tools, g.reasoning), (1_048_576, 65_536, None, Some(true)));
        let mistral =
            r#"{"data":[{"id":"mistral-big","max_context_length":131072,"capabilities":{"function_calling":true}}]}"#;
        assert_eq!(parse_models(mistral)[0].tools, Some(true));
        // OpenAI's list says nothing: everything stays unknown rather than guessed.
        let openai = &parse_models(r#"{"data":[{"id":"gpt-6-luna"}]}"#)[0];
        assert_eq!((openai.context, openai.max_output, openai.tools, openai.reasoning), (0, 0, None, None));
        let free = RemoteModel { price_in: Some(0.0), price_out: Some(0.0), ..RemoteModel::new("f", "f") };
        assert!(free.is_free() && free.badges() == ["FREE"]);
    }

    #[test]
    fn reads_a_bare_array_list() {
        let together = r#"[{"id":"Qwen/Qwen3-80B","type":"chat"},{"id":"BAAI/bge-large","type":"embedding"}]"#;
        assert_eq!(ids(&parse_models(together)), ["Qwen/Qwen3-80B"]);
    }

    #[test]
    fn reads_context_and_prices() {
        let json = r#"{"data":[{"id":"anthropic/claude-sonnet-5-5","name":"Claude","context_length":200000,"pricing":{"prompt":"0.000003","completion":"0.000015"}},{"id":"free/model:free","context_length":32768,"pricing":{"prompt":"0","completion":"0"}},{"id":"plain/model"}]}"#;
        let m = parse_models(json);
        let c = m.iter().find(|m| m.id.starts_with("anthropic")).unwrap();
        assert_eq!((c.context, c.price_in, c.price_out), (200_000, Some(3.0), Some(15.0)));
        assert_eq!(c.price_label().as_deref(), Some("$3 / $15 per M"));
        assert_eq!(c.context_label(), "200K");
        let f = m.iter().find(|m| m.id.starts_with("free")).unwrap();
        assert_eq!(f.price_label().as_deref(), Some("free"));
        let p = m.iter().find(|m| m.id.starts_with("plain")).unwrap();
        assert_eq!((p.context, p.price_label()), (0, None));
        assert_eq!(context_label(1_000_000), "1M");
        assert_eq!(context_label(131_072), "131K");
    }

    #[test]
    fn unknown_context_falls_back_by_provider() {
        assert_eq!(fallback_context("https://api.anthropic.com/v1"), 200_000);
        assert_eq!(fallback_context("https://openrouter.ai/api/v1"), 131_072);
        assert_eq!(fallback_context("https://generativelanguage.googleapis.com/v1beta/openai"), 1_000_000);
        assert_eq!(fallback_context("https://api.sarvam.ai/v1"), 32_768);
        assert_eq!(fallback_context("http://192.168.1.5:8080/v1"), 32_768);
    }

    #[test]
    fn the_model_list_cache_expires() {
        let m = vec![RemoteModel {
            context: 200_000,
            price_in: Some(3.0),
            max_output: 8_192,
            tools: Some(true),
            reasoning: Some(false),
            ..RemoteModel::new("a/b", "A B")
        }];
        let text = cache_json(&m, 1000);
        assert_eq!(cache_parse(&text, 1000 + CACHE_SECS, CACHE_SECS), Some(m));
        assert_eq!(cache_parse(&text, 1001 + CACHE_SECS, CACHE_SECS), None);
        assert_eq!(cache_parse("nope", 0, 10), None);
    }

    #[test]
    fn searches_by_words() {
        let models = vec![
            RemoteModel::new("openai/gpt-6-luna", "OpenAI: GPT-6 Luna"),
            RemoteModel::new("anthropic/claude-sonnet-5-5", "Claude Sonnet"),
        ];
        assert_eq!(search(&models, "claude son").len(), 1);
        assert_eq!(search(&models, "").len(), 2);
    }
}
