# caix

<!-- ccid:security:begin (rendered by ccid render; do not edit by hand) -->
**Security and dependencies:** watched by Renovate (with OSV vulnerability alerts); an update is merged only when its tests pass. See the [security policy](SECURITY.md).
<!-- ccid:security:end -->

`caix` is letter `x` of the `cai` family in `corbet-ai`: **translation at the
border** (protocols; briefs rendered per harness and tier).

## What is here

- `caix translate` and `caix::translate`: a provider's request, or a tool list,
  turned into what the gateway `caig` takes.
- `caix render` and `caix::render`: one brief for one harness and tier, with its
  tool servers.
- `caix::border`: the data types of a rendered brief, in the shape of
  `schemas/border-translate.schema.json`.

Responses and streams are not translated; `caig` reads a provider's reply.

## Render

    caix render --harness H --kind K --tier T --brief FILE --cards-dir DIR
        --profiles-dir DIR [--tools FILE] [--json]

Without `--json` the brief is printed byte for byte, ready for the harness's
standard input or brief file. With `--json` the whole rendering is printed:

| field | where it comes from |
|---|---|
| `harness` | `--harness`, whose card, `H.toml` in `--cards-dir` (`caih` harness cards), is the only card read |
| `kind` | `--kind`, the kind of work |
| `tier` | `--tier`, which must be on the ladder that the `caip` profiles in `--profiles-dir` declare for that kind |
| `brief_via` | the card's launches, which must all take the brief on `stdin` or all as `file-arg` |
| `rendered_brief`, `brief_sha256` | the brief, unchanged, and its SHA-256 |
| `mcp_servers` | the MCP servers of the `cait` tool registry `--tools`, as `cait render` writes them; absent without `--tools` |
| `requires_env` | by server, the names of the environment variables those servers need, as `cait render` names them; absent without `--tools` |
| `protocol_warnings` | each tool left out (not an MCP server, or not reached over stdio), a card declared review-only or rare, and each field of the card that is unknown here; also on standard error |

A card names its schema as `schema = "major.minor"`; one that names none is
`1.0`. A field added to cards is a smaller step: caix passes it over and names
it. A changed meaning is a larger step: a card of another major version is
refused, naming its schema. Starting a harness is stricter: the `caih` launcher
starts nothing from a card with a field it does not know.

caix does not reword a brief for a harness or a tier, and it does not apply the
settings of a tier: a tier that declares no tools still gets the servers of
`--tools`. caix reads no environment variable: whoever starts the harness sets
each one in `requires_env`, and refuses when one is not set, by name and never
with a value.

## Translate

    caix translate --from anthropic|openai-compat|mcp --to anthropic|openai-compat [--input FILE]

The input is one JSON document, from `FILE` or standard input. `--from` is its
protocol: an Anthropic Messages request, an OpenAI Chat Completions request, or
the result object of an MCP `tools/list` call. An Anthropic or OpenAI document
that holds only `tools` is read as a tool list.

`--to` is the `caig` provider the request is going to. **What caix prints is
`caig`'s own request, not the provider's wire format**: `caig` writes that when
it sends, so the family has one encoder. A tool list comes out as
`{"tools":[{"name","description","input_schema"}]}`, with `strict` where a tool
asks for it.

    caix translate --from anthropic --to openai-compat --input request.json |
        caig complete --provider openai-compat --endpoint "$URL" --key-env "$NAME"

caix reads no key, sends nothing and leaves the input as it is.

### Nothing is lost in silence

Every field of the document is carried, named in a notice on standard error, or
refused. A `null` counts as absent.

| Outcome | What |
|---|---|
| carried | model, instructions, text, images (base64 or by address), documents that travel in the request, tool definitions (`strict` included), tool calls and their results, tool choice, token limit, temperature, `top_p`, stop sequences, effort, output schema, service tier, the end user's id, `stream` |
| carried to `anthropic` only | `top_k`, thinking and the thinking blocks of earlier turns, documents by address, `inference_geo`, `container`, a failed tool result (`is_error`), cache marks |
| notice `dropped` | a cache mark that is not carried, `prompt_cache_key`, OpenAI `metadata`, `user` where `safety_identifier` names someone else, an output schema's `name`, a streamed call's `index`, disabled `thinking` towards `openai-compat` (it cannot be told, and a reasoning model there may think); MCP `title`, `annotations`, `outputSchema`, `_meta`, `icons`, `execution` |
| notice `joined text blocks` | several instruction blocks or messages (`system` and `developer` alike), put into one string with a blank line (`\n\n`) between them |
| accepted, saying nothing new | `tool_choice` auto, `parallel_tool_calls` true, `n` 1, `store` false, empty `stop`, `strict` false, `is_error` false, `stream_options.include_usage`; from OpenAI also `top_p` 1, zero penalties, empty `logit_bias`, `logprobs` false, `response_format` text, empty `annotations`, empty call `arguments` (read as `{}`) |
| refused | everything else, among it documents given as text or by file id, a document's `context` or enabled citations, audio, addresses that are not `http(s)` or hold login details, server tools, a response format other than `text` or a strict JSON schema, an MCP list with a `nextCursor` |

A cache mark says what a provider may keep, not what the model reads, so it never
causes a refusal. For an `anthropic` request, an `ephemeral` mark on a tool, a non-thinking message block, or the last non-empty instruction block is carried. Any other mark, such as one inside a
tool result or the request-wide one, and every mark for `openai-compat`, is named
as dropped: the request may cost more.

Numbers go through as written, however long they are. Two things keep a document
from changing on the way:

- **A repeated key**, at any depth, also inside a call's `arguments`: only one of
  its values could survive.
- **A key the JSON reader keeps for itself** (`$serde_json::private::...`): it
  would be read as something else.

The keys of every object come out sorted, those of tool schemas included.

The target adds its own limits, because its protocol, or `caig` on the way there,
has no place for something:

| Target | What caix does |
|---|---|
| `openai-compat` | refuses `top_k`, non-disabled `thinking` and thinking blocks, a document by address, a document inside a tool result, `inference_geo`, `container`, a failed tool result, an image inside a tool result, and a text after a tool call in an assistant turn (it would move in front of the call) |
| `anthropic` | refuses a temperature above 1; says when a request sets no token limit, for which `caig` sends 4096 |

Tool results always come out in a `tool` message, the only place from which
`caig` sends them to an OpenAI-compatible provider. Instructions that follow the
first message of an OpenAI conversation are refused, since they would move to
the front. Words such as effort and service tier go through as written: the
provider answers for those it does not know.

## Exit codes

| code | meaning |
|---|---|
| `0` | done; notices and warnings, if any, on standard error |
| `1` | unsupported or invalid: a document, a brief, a card, a tool registry or a harness |
| `2` | usage, or an input or output that could not be used |

A refusal names the place and never repeats a value.

## As a library

```rust
use caix::render::{Order, render};
use caix::translate::{Source, Target, translate};

let translation = translate(Source::Anthropic, Target::OpenAiCompat, document)?;

let (card, added_fields) = caih::read_card(cards_dir, "claude")?;
let profiles = caip::load_profiles(profiles_dir)?;
let order = Order { harness: "claude", kind: "act", tier: "standard", brief: &brief };
let rendering = render(order, &[card], &profiles, Some(&registry))?;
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
