# Cloud providers

What `trip home` (models view, cloud section) walks someone through, and the facts behind it.
The provider table lives in `crates/trip/src/providers.rs`; the pane's steps are the `steps` of each
entry. Checked 2026-12-02 against each provider's own documentation. Anything the official pages did
not state is marked **unverified** and is either from earlier knowledge or left to the live check.

The harness speaks the OpenAI chat API (`POST {base}/chat/completions`, tool calls, streaming) to every
provider, so each entry needs a base URL, a bearer key, and a model that supports tool calls. Pressing
**test** in the TUI does two real requests with a 25 second limit: `GET {base}/models` (this proves the key
and gives the picker its list) and a one-word chat with the preferred model. Keys are checked for shape first
(`validate_key`), stored `0600` in `~/.config/tripppin/ai` (the active one) and `~/.config/tripppin/cloud-keys`
(every connected one, so switching is one click), and are never logged or drawn.

| Provider | Key page | Needs billing first | Key starts with | Base URL | Default model |
|---|---|---|---|---|---|
| Anthropic | https://platform.claude.com/settings/keys | yes, credit (unverified on the quickstart) | `sk-ant-` | `https://api.anthropic.com/v1` | `claude-sonnet-5-5` |
| OpenAI | https://platform.openai.com/api-keys | docs only say credit raises limits; assume yes | `sk-` (unverified) | `https://api.openai.com/v1` | `gpt-6.2-astra` |
| Google Gemini | https://aistudio.google.com/apikey | no (free tier; unverified on the compat page) | `AIza` (unverified) | `https://generativelanguage.googleapis.com/v1beta/openai` | `gemini-3.8-flash` |
| OpenRouter | https://openrouter.ai/keys | only for non-free models (unverified) | `sk-or-v1-` + 64 hex | `https://openrouter.ai/api/v1` | `openai/gpt-6-luna` |
| Hugging Face | https://huggingface.co/settings/tokens/new?tokenType=fineGrained | small monthly credit, then pay as you go | `hf_` (unverified) | `https://router.huggingface.co/v1` | `deepseek-ai/DeepSeek-V4.1-Flash` |
| Groq | https://console.groq.com/keys | free tier (unverified) | `gsk_` (unverified) | `https://api.groq.com/openai/v1` | first of gpt-oss-120b, kimi-k2, llama-3.3-70b |
| Mistral | https://console.mistral.ai/api-keys (unverified) | free Experiment plan (unverified) | none stated | `https://api.mistral.ai/v1` (unverified) | `mistral-small-latest` |
| DeepSeek | https://platform.deepseek.com/api_keys | yes, a topped-up or granted balance | `sk-` (unverified) | `https://api.deepseek.com` | `deepseek-flash` |
| xAI | https://console.x.ai (API Keys) | yes, credits must be loaded | `xai-` (unverified) | `https://api.x.ai/v1` | `grok-4.7` |
| Together AI | https://api.together.ai/settings/projects/~current/api-keys | assume yes (docs silent) | none stated | `https://api.together.ai/v1` | picked from the list (Qwen, DeepSeek, Llama, gpt-oss, MiniMax) |
| Any OpenAI-compatible URL | n/a | n/a | none | the address you type, ending in `/v1` | picked from the list |

## Per provider

### Anthropic (Claude)
1. Sign up at https://platform.claude.com (the Claude Console).
2. Add credit in Settings, Billing.
3. Open https://platform.claude.com/settings/keys, Create Key, copy it (shown once).
- Compatible layer: `https://api.anthropic.com/v1/`. Docs call it a way to test and compare, not the long-term
  production path; tool calls work, `strict` is ignored, one choice only, thinking text is not returned.
- Models with tool calls listed there: `claude-sonnet-5-5`, `claude-opus-5-5`, `claude-haiku-5-5`, and others.
- `tool_choice` forcing is rejected by some 5.x models; the harness uses `auto`.
- Gap: personal or service-account keys scoped to an organization also need an `anthropic-workspace-id` header.
  The harness does not send one yet; a plain Developer API key works.
- Listing uses `x-api-key` and `anthropic-version` headers (`Auth::Anthropic`).

### OpenAI
1. https://platform.openai.com, sign in. 2. Add credit at https://platform.openai.com/account/billing/overview.
3. https://platform.openai.com/api-keys, Create new secret key.
- Newer models reject `max_tokens`; the test retries with `max_completion_tokens` when the server asks.
- Quickstart example model: `gpt-6.2-astra`.

### Google Gemini (AI Studio)
1. Sign in at https://aistudio.google.com. 2. https://aistudio.google.com/apikey, Create API key.
- OpenAI compatibility at `https://generativelanguage.googleapis.com/v1beta/openai/`; tools are supported with
  `tool_choice: "auto"`. The list endpoint returns `models/<id>`; the harness strips the prefix.
- Docs examples use `gemini-4-hydrogen` and `gemini-3.8-flash`.

### OpenRouter
1. https://openrouter.ai, sign up. 2. https://openrouter.ai/keys, Create Key (set a credit limit).
- Keys are `sk-or-v1-` and 64 lowercase hex characters (73 total). The model list is public; the key is
  checked at `GET /api/v1/key`. The list is filtered to models that advertise `tools`.

### Hugging Face (Inference Providers)
1. https://huggingface.co, sign in. 2. https://huggingface.co/settings/tokens/new?tokenType=fineGrained, tick
   "Make calls to Inference Providers".
- `https://router.huggingface.co/v1` is a drop-in for chat completions; `GET /v1/models` lists models.
  Suffix a model id with `:fastest`, `:cheapest` or `:<provider>` to steer routing.
- Docs example: `deepseek-ai/DeepSeek-V4.1-Flash`. PRO, Team and Enterprise include monthly credits; the
  amount for free accounts is not on the page (unverified).

### Groq
1. https://console.groq.com. 2. https://console.groq.com/keys, Create API Key.
- OpenAI base `https://api.groq.com/openai/v1`. Docs quickstart model: `llama-3.3-70b-versatile`. Whether it
  needs billing, the `gsk_` prefix and which models take tools were not on the pages read (unverified); the list
  call drops models Groq marks inactive.

### Mistral
1. https://console.mistral.ai (Studio). 2. Create a key under API keys.
- The pages read did not state the base URL, plan or billing rules. `https://api.mistral.ai/v1` and the free
  Experiment plan are from earlier knowledge (unverified). Chat endpoint `POST /v1/chat/completions` is
  confirmed by the API index.

### DeepSeek
1. https://platform.deepseek.com. 2. Top up (fees come from a topped-up or granted balance).
3. https://platform.deepseek.com/api_keys.
- Base `https://api.deepseek.com` (OpenAI format; there is also `/anthropic`). Models `deepseek-flash`
  (V4.1 Flash) and `deepseek-v4-pro`, both marked as supporting tool calls. Old names still work but are served
  by the flash model.

### xAI (Grok)
1. https://console.x.ai, create an account. 2. Load credits (required). 3. API Keys, create one.
- Base `https://api.x.ai/v1`, used with the OpenAI SDK by changing the base URL. Example model `grok-4.7`.

### Together AI
1. https://api.together.ai. 2. https://api.together.ai/settings/projects/~current/api-keys (shown once).
- Base `https://api.together.ai/v1`, works with the OpenAI SDK. `GET /models` returns a bare JSON array with a
  `type` field; the harness keeps chat-type models. Docs example: `MiniMaxAI/MiniMax-M3.1-Flash`.

### Any OpenAI-compatible URL
Ollama (`http://<ip>:11434/v1`, start with `OLLAMA_HOST=0.0.0.0`), LM Studio (`http://<ip>:1234/v1`, "Serve on
Local Network"), llama.cpp `llama-server` (`http://<ip>:8080/v1`), vLLM. A key is only sent if you type one. Pick a
model that supports tool calls, or the AI can only talk.

## Sources
- https://platform.claude.com/docs/en/cli-sdks-libraries/libraries/openai-sdk and /docs/en/get-started
- https://aistudio.google.com/docs/openai
- https://openrouter.ai/docs/api-reference/authentication
- https://huggingface.co/docs/inference-providers/index
- https://console.groq.com/docs/quickstart and /docs/openai
- https://docs.mistral.ai/api/
- https://api-docs.deepseek.com/ and /quick_start/pricing
- https://docs.grok.com/docs/tutorial
- https://docs.together.ai/docs/quickstart
- https://developers.openai.com/api/docs/quickstart
