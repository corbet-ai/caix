# caix

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

`caix` is letter `x` of the `cai` family in `corbet-ai`: **translation at the
border** (protocols; skills and briefs rendered per harness and tier).

## What is here

- `caix translate` and `caix::translate`: a provider's request, or a tool list,
  turned into what the gateway `caig` takes.
- `caix::border`: the data types of a rendered brief, in the shape of
  `schemas/border-translate.schema.json`.

`caix render`, which renders a brief for a harness and a tier, is not built yet.
Responses and streams are not translated; `caig` reads a provider's reply.

## Translate

    caix translate --from anthropic|openai-compat|mcp --to anthropic|openai-compat [--input FILE]

The input is one JSON document, from `FILE` or standard input. `--from` is its
protocol: an Anthropic Messages request, an OpenAI Chat Completions request, or
the result object of an MCP `tools/list` call. An Anthropic or OpenAI document
that holds only `tools` is read as a tool list.

`--to` is the `caig` provider the request is going to. **What caix prints is
`caig`'s own request, not the provider's wire format**: `caig` writes that when
it sends, so the family has one encoder. A tool list comes out as
`{"tools":[{"name","description","input_schema"}]}`.

    caix translate --from anthropic --to openai-compat --input request.json |
        caig complete --provider openai-compat --endpoint "$URL" --key-env "$NAME"

caix reads no key, sends nothing and leaves the input as it is.

### Nothing is lost in silence

Every field of the document is carried, named in a notice on standard error, or
refused. A `null` counts as absent.

| Outcome | What |
|---|---|
| carried | model, instructions, text, base64 images, tool definitions, tool calls and their results, token limit, temperature, `stream` |
| notice `dropped` | `cache_control`, `prompt_cache_key`, `metadata`, `user`, `safety_identifier`, a streamed call's `index`; MCP `title`, `annotations`, `outputSchema`, `_meta`, `icons`, `execution` |
| accepted, saying nothing new | `tool_choice` auto, `parallel_tool_calls` true, `n` 1, `store` false, empty `stop`, `strict` false, disabled `thinking`, `is_error` false, `stream_options.include_usage`; from OpenAI also `top_p` 1, zero penalties, empty `logit_bias`, `logprobs` false, `response_format` text |
| refused | everything else, among it `top_p`, `top_k`, stop sequences, a forced or forbidden tool choice, thinking, a failed tool result (`is_error`), documents, audio, image addresses, server tools, strict schemas, response formats, an MCP list with a `nextCursor` |

Most of the refusals are things `caig`'s request has no field for yet.

The target adds its own limits, because `caig` would otherwise lose something on
the way there:

| Target | What caix does |
|---|---|
| `openai-compat` | refuses an image inside a tool result; joins several text blocks of one message or result with a blank line, with a notice |
| `anthropic` | refuses a temperature above 1 |

Tool results always come out in a `tool` message, the only place from which
`caig` sends them to an OpenAI-compatible provider. Instructions that follow the
first message of an OpenAI conversation are refused, since they would move to
the front. When a request sets no token limit, `caig` sends 4096 to Anthropic.

### Exit codes

| code | meaning |
|---|---|
| `0` | done; notices, if any, on standard error |
| `1` | unsupported or invalid document: `caix: unsupported: <place>` or `caix: invalid: <place>: expected <what>` |
| `2` | usage, or the input or output could not be used |

A refusal names the place and never repeats a value.

### As a library

```rust
use caix::translate::{Source, Target, translate};

let translation = translate(Source::Anthropic, Target::OpenAiCompat, document)?;
```

## Build and checks

    cargo fmt --all -- --check
    cargo test --locked --all-targets
    cargo clippy --all-targets --locked -- -D warnings

`.ci/ccid.toml` declares these checks; `.ci/jobs.json` and `.forgejo/workflows/`
are the generated files of that declaration.

## Releases

A release is built when it is dispatched, never on a commit: one static x86_64
Linux binary (`caix-v<version>-x86_64-unknown-linux-musl`), plus `SHA256SUMS`
added by promotion, tagged `caix-v<version>`. See `.ci/release.toml` and
`.ci/caix-release-build.sh`.

## Licence

LGPL-3.0-only with the LGPL-3.0 linking exception (`LICENSE`, `LICENSE.md`,
`LICENSES/`).
